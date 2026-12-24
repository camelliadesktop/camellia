// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! The dock's model (E3 design SS6.1): what is in the dock, and what a click
//! means. Pure -- no FIDL, no iced -- and unit-tested off device.
//!
//! [`derive`] turns the library (E4's `camellia_apps`), its favourites and
//! a `WatchWindows` snapshot into an ordered item list; [`click`] and [`menu`] are the click
//! policy and the context menu's rows. The view draws whatever these say.

use camellia_l10n::fl;
use std::collections::HashMap;

pub use camellia_apps::AppEntry;
use winit_fuchsia_runtime::shell::{WindowState, WindowSummary};

/// One of an item's windows, as the dock needs it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowRef {
    pub id: u64,
    pub title: String,
    pub workspace: u32,
    pub focused: bool,
    pub attention: bool,
    pub minimized: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ItemKind {
    /// The launcher button, first. A placeholder until E4.
    Launcher,
    /// A library application: favourite, running, or both.
    App(AppEntry),
    /// A running window whose app_id is in no library entry: shown by its
    /// title, with a generic icon.
    Foreign { app_id: String, title: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub kind: ItemKind,
    pub pinned: bool,
    /// Bottom-to-top in stacking order, as the snapshot lists them.
    pub windows: Vec<WindowRef>,
    /// Set by a launch click; cleared by a window appearing or by
    /// [`LAUNCH_PULSE_MS`] elapsing.
    pub launching_since: Option<i64>,
}

impl Item {
    /// The key a window's `app_id` is matched against. `None` for the
    /// launcher.
    pub fn app_id(&self) -> Option<String> {
        match &self.kind {
            ItemKind::Launcher => None,
            ItemKind::App(a) => Some(a.id.clone()),
            ItemKind::Foreign { app_id, .. } => Some(app_id.clone()),
        }
    }

    pub fn name(&self) -> String {
        match &self.kind {
            ItemKind::Launcher => fl!("launcher"),
            ItemKind::App(a) => a.name.clone(),
            ItemKind::Foreign { title, app_id } => {
                if title.is_empty() {
                    app_id.clone()
                } else {
                    title.clone()
                }
            }
        }
    }

    /// The icon name to draw. `None` for the generic icon.
    pub fn icon(&self) -> Option<&str> {
        match &self.kind {
            ItemKind::Launcher => Some("camellia-logo"),
            ItemKind::App(a) if !a.icon.is_empty() => Some(&a.icon),
            _ => None,
        }
    }

    /// P1: the app's own icon file, drawn in place of [`Self::icon`].
    pub fn icon_file(&self) -> Option<std::path::PathBuf> {
        match &self.kind {
            ItemKind::App(a) => a.icon_file_path(),
            _ => None,
        }
    }

    /// The library entry, for the launch rule.
    pub fn entry(&self) -> Option<&AppEntry> {
        match &self.kind {
            ItemKind::App(a) => Some(a),
            _ => None,
        }
    }

    pub fn focused(&self) -> bool {
        self.windows.iter().any(|w| w.focused)
    }

    pub fn attention(&self) -> bool {
        self.windows.iter().any(|w| w.attention)
    }
}

/// How long a launch pulses with no window appearing.
pub const LAUNCH_PULSE_MS: i64 = 10_000;

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Model {
    pub items: Vec<Item>,
    /// The index of the last pinned item, when both halves exist -- the
    /// separator is drawn after it. The launcher does not count as a half.
    pub separator_after: Option<usize>,
}

/// Build the item list.
///
/// Order: the launcher; the favourites in library order, present whether
/// running or not; a separator; then every running application that is not
/// a favourite, in **first-seen** order carried over from `prev` so a window
/// opening does not reshuffle the tail. Windows on every workspace count.
/// `favorites` are ids; one in no library entry is skipped (the library's
/// parser warns).
pub fn derive(
    registry: &[AppEntry],
    favorites: &[String],
    windows: &[WindowSummary],
    prev: &Model,
    now_ms: i64,
) -> Model {
    let by_app: HashMap<String, Vec<WindowRef>> = {
        let mut m: HashMap<String, Vec<WindowRef>> = HashMap::new();
        for w in windows {
            m.entry(w.app_id.clone()).or_default().push(WindowRef {
                id: w.id,
                title: w.title.clone(),
                workspace: w.workspace,
                focused: w.focused,
                attention: w.attention,
                minimized: w.state == WindowState::Minimized,
            });
        }
        m
    };
    let previous_launch: HashMap<String, i64> =
        prev.items.iter().filter_map(|i| Some((i.app_id()?, i.launching_since?))).collect();
    let launching = |app_id: &str, has_windows: bool| -> Option<i64> {
        if has_windows {
            return None;
        }
        previous_launch.get(app_id).copied().filter(|since| now_ms - since < LAUNCH_PULSE_MS)
    };

    let mut items = vec![Item {
        kind: ItemKind::Launcher,
        pinned: true,
        windows: Vec::new(),
        launching_since: None,
    }];
    let mut seen: Vec<String> = Vec::new();
    for id in favorites {
        let Some(entry) = registry.iter().find(|a| &a.id == id) else { continue };
        let app_id = entry.id.clone();
        if seen.contains(&app_id) {
            continue;
        }
        let windows = by_app.get(&app_id).cloned().unwrap_or_default();
        items.push(Item {
            launching_since: launching(&app_id, !windows.is_empty()),
            kind: ItemKind::App(entry.clone()),
            pinned: true,
            windows,
        });
        seen.push(app_id);
    }
    let pinned_count = items.len();

    // The running tail: previous order first, then new arrivals in snapshot
    // (stacking) order.
    let mut tail_order: Vec<String> = prev
        .items
        .iter()
        .filter(|i| !i.pinned)
        .filter_map(|i| i.app_id())
        .filter(|id| by_app.contains_key(id) && !seen.contains(id))
        .collect();
    for w in windows {
        if !seen.contains(&w.app_id) && !tail_order.contains(&w.app_id) {
            tail_order.push(w.app_id.clone());
        }
    }
    for app_id in tail_order {
        let windows = by_app.get(&app_id).cloned().unwrap_or_default();
        let kind = match registry.iter().find(|a| a.id == app_id) {
            Some(entry) => ItemKind::App(entry.clone()),
            None => ItemKind::Foreign {
                app_id: app_id.clone(),
                title: windows.first().map(|w| w.title.clone()).unwrap_or_default(),
            },
        };
        items.push(Item { kind, pinned: false, windows, launching_since: None });
    }

    let separator_after =
        if pinned_count > 1 && items.len() > pinned_count { Some(pinned_count - 1) } else { None };
    Model { items, separator_after }
}

/// What a left click on an item does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClickAction {
    /// By app id, through the app host.
    Launch(String),
    /// A `camellia:settings` entry (G6's verb).
    OpenSettings,
    /// P5.
    OpenStore,
    /// M1: open (or raise) the System Monitor, as `OpenStore` does the Store.
    OpenMonitor,
    Activate(u64),
    OpenLauncher,
    Nothing,
}

/// Not running: launch. Running, none of its windows focused: activate the
/// topmost. One of its windows focused: activate the next one after it,
/// wrapping -- which is *nothing* when it has exactly one (a focused
/// single-window app does not minimize on click, by decision).
pub fn click(item: &Item) -> ClickAction {
    if item.kind == ItemKind::Launcher {
        return ClickAction::OpenLauncher;
    }
    if item.windows.is_empty() {
        return match item.entry().map(|e| camellia_apps::launch_kind(e, &[])) {
            Some(camellia_apps::LaunchKind::Launch(id)) => ClickAction::Launch(id),
            Some(camellia_apps::LaunchKind::Settings) => ClickAction::OpenSettings,
            Some(camellia_apps::LaunchKind::Store) => ClickAction::OpenStore,
            Some(camellia_apps::LaunchKind::Monitor) => ClickAction::OpenMonitor,
            _ => ClickAction::Nothing,
        };
    }
    match item.windows.iter().position(|w| w.focused) {
        None => ClickAction::Activate(item.windows.last().map(|w| w.id).unwrap_or(0)),
        Some(_) if item.windows.len() == 1 => ClickAction::Nothing,
        Some(i) => {
            // "Next" in the cycle walks *down* the stack, so repeated clicks
            // visit every window before returning to the top one.
            let next = (i + item.windows.len() - 1) % item.windows.len();
            ClickAction::Activate(item.windows[next].id)
        }
    }
}

/// One row of the context menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuRow {
    /// A window: its title, and whether it is the focused one.
    Window {
        id: u64,
        title: String,
        focused: bool,
    },
    Divider,
    MinimizeAll(Vec<u64>),
    CloseAll(Vec<u64>),
    /// Present and disabled until favourites are writable (A6 v2).
    Pin {
        enabled: bool,
    },
    Unpin {
        enabled: bool,
    },
}

impl MenuRow {
    pub fn label(&self) -> String {
        match self {
            MenuRow::Window { title, .. } => {
                if title.is_empty() {
                    fl!("window")
                } else {
                    title.clone()
                }
            }
            MenuRow::Divider => String::new(),
            MenuRow::MinimizeAll(_) => fl!("minimize-all"),
            MenuRow::CloseAll(_) => fl!("close-all"),
            MenuRow::Pin { .. } => fl!("pin"),
            MenuRow::Unpin { .. } => fl!("unpin"),
        }
    }
}

/// The context menu for an item: one row per window, then the bulk verbs,
/// then pin/unpin. `None` for the launcher, which has no menu.
pub fn menu(item: &Item) -> Option<Vec<MenuRow>> {
    if item.kind == ItemKind::Launcher {
        return None;
    }
    let mut rows = Vec::new();
    for (n, w) in (1u32..).zip(&item.windows) {
        let title =
            if w.title.is_empty() { fl!("window-number", number = n) } else { w.title.clone() };
        rows.push(MenuRow::Window { id: w.id, title, focused: w.focused });
    }
    if !item.windows.is_empty() {
        rows.push(MenuRow::Divider);
        let ids: Vec<u64> = item.windows.iter().map(|w| w.id).collect();
        if item.windows.iter().any(|w| !w.minimized) {
            rows.push(MenuRow::MinimizeAll(ids.clone()));
        }
        rows.push(MenuRow::CloseAll(ids));
        rows.push(MenuRow::Divider);
    }
    if item.pinned {
        rows.push(MenuRow::Unpin { enabled: false });
    } else {
        rows.push(MenuRow::Pin { enabled: false });
    }
    Some(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, stem: &str) -> AppEntry {
        AppEntry {
            id: stem.into(),
            name: name.into(),
            names: Default::default(),
            icon: "x".into(),
            icon_file: String::new(),
            url: format!("fuchsia-pkg://fuchsia.com/{stem}_pkg#meta/{stem}.cm"),
            keywords: vec![],
            categories: vec![],
            hidden: false,
            mime_types: vec![],
            applet: None,
        }
    }

    fn win(id: u64, app: &str, focused: bool) -> WindowSummary {
        WindowSummary {
            id,
            title: format!("t{id}"),
            app_id: app.into(),
            state: WindowState::Normal,
            workspace: 0,
            focused,
            attention: false,
        }
    }

    fn registry() -> Vec<AppEntry> {
        vec![entry("Gallery", "gallery"), entry("Hello", "hello"), entry("Play", "play")]
    }

    fn favs() -> Vec<String> {
        vec!["gallery".into(), "hello".into()]
    }

    #[test]
    fn launcher_then_favourites_then_running_tail() {
        let m = derive(
            &registry(),
            &favs(),
            &[win(1, "play", true), win(2, "unknown", false)],
            &Model::default(),
            0,
        );
        let names: Vec<String> = m.items.iter().map(|i| i.name()).collect();
        assert_eq!(names, vec!["Launcher", "Gallery", "Hello", "Play", "t2"]);
        assert_eq!(m.separator_after, Some(2), "after the last favourite");
        assert!(m.items[3].pinned == false && matches!(m.items[3].kind, ItemKind::App(_)));
        assert!(matches!(m.items[4].kind, ItemKind::Foreign { .. }));
        assert_eq!(m.items[4].icon(), None, "a foreign app wears the generic icon");
    }

    #[test]
    fn a_favourite_that_is_running_is_one_item_with_its_windows() {
        let m = derive(
            &registry(),
            &favs(),
            &[win(1, "gallery", false), win(2, "gallery", true)],
            &Model::default(),
            0,
        );
        assert_eq!(m.items.len(), 3);
        assert_eq!(m.items[1].windows.len(), 2);
        assert!(m.items[1].focused());
        assert_eq!(m.separator_after, None, "no unpinned half, no separator");
    }

    #[test]
    fn no_separator_between_the_launcher_and_a_running_tail_alone() {
        let m = derive(&registry(), &[], &[win(1, "play", false)], &Model::default(), 0);
        assert_eq!(m.items.len(), 2);
        assert_eq!(m.separator_after, None);
    }

    #[test]
    fn the_tail_keeps_first_seen_order_across_snapshots() {
        let first = derive(
            &registry(),
            &[],
            &[win(1, "a", false), win(2, "b", false)],
            &Model::default(),
            0,
        );
        // `b` is now on top and `c` arrived.
        let second = derive(
            &registry(),
            &[],
            &[win(1, "a", false), win(3, "c", false), win(2, "b", true)],
            &first,
            0,
        );
        let ids: Vec<String> = second.items.iter().filter_map(|i| i.app_id()).collect();
        assert_eq!(ids, vec!["a", "b", "c"]);
        // And an app that left is gone.
        let third = derive(&registry(), &[], &[win(2, "b", true)], &second, 0);
        let ids: Vec<String> = third.items.iter().filter_map(|i| i.app_id()).collect();
        assert_eq!(ids, vec!["b"]);
    }

    #[test]
    fn a_favourite_not_in_the_registry_is_skipped_and_duplicates_collapse() {
        let mut favs = favs();
        favs.push("nope".into());
        favs.push("gallery".into());
        let m = derive(&registry(), &favs, &[], &Model::default(), 0);
        assert_eq!(m.items.len(), 3);
    }

    #[test]
    fn click_policy() {
        let m = derive(
            &registry(),
            &favs(),
            &[win(1, "hello", false), win(2, "hello", true), win(3, "hello", false)],
            &Model::default(),
            0,
        );
        assert_eq!(click(&m.items[0]), ClickAction::OpenLauncher);
        let gallery = &registry()[0];
        assert_eq!(click(&m.items[1]), ClickAction::Launch(gallery.id.clone()));
        // Focused (window 2 in the middle of the stack): cycle down to 1.
        assert_eq!(click(&m.items[2]), ClickAction::Activate(1));
        // Not focused: the topmost.
        let m = derive(
            &registry(),
            &favs(),
            &[win(1, "hello", false), win(2, "hello", false)],
            &Model::default(),
            0,
        );
        assert_eq!(click(&m.items[2]), ClickAction::Activate(2));
        // Focused with one window: nothing.
        let m = derive(&registry(), &favs(), &[win(1, "hello", true)], &Model::default(), 0);
        assert_eq!(click(&m.items[2]), ClickAction::Nothing);
        // Cycling from the bottom wraps to the top.
        let m = derive(
            &registry(),
            &favs(),
            &[win(1, "hello", true), win(2, "hello", false)],
            &Model::default(),
            0,
        );
        assert_eq!(click(&m.items[2]), ClickAction::Activate(2));
    }

    #[test]
    fn the_launch_pulse_survives_until_a_window_appears_or_expires() {
        let mut m = derive(&registry(), &favs(), &[], &Model::default(), 0);
        m.items[1].launching_since = Some(1_000);
        let again = derive(&registry(), &favs(), &[], &m, 2_000);
        assert_eq!(again.items[1].launching_since, Some(1_000));
        let landed = derive(&registry(), &favs(), &[win(9, "gallery", true)], &again, 3_000);
        assert_eq!(landed.items[1].launching_since, None);
        let expired = derive(&registry(), &favs(), &[], &m, 1_000 + LAUNCH_PULSE_MS);
        assert_eq!(expired.items[1].launching_since, None);
    }

    #[test]
    fn menu_rows() {
        let m = derive(
            &registry(),
            &favs(),
            &[win(1, "hello", true), win(2, "hello", false)],
            &Model::default(),
            0,
        );
        assert_eq!(menu(&m.items[0]), None, "the launcher has no menu");
        let rows = menu(&m.items[2]).unwrap();
        assert_eq!(
            rows,
            vec![
                MenuRow::Window { id: 1, title: "t1".into(), focused: true },
                MenuRow::Window { id: 2, title: "t2".into(), focused: false },
                MenuRow::Divider,
                MenuRow::MinimizeAll(vec![1, 2]),
                MenuRow::CloseAll(vec![1, 2]),
                MenuRow::Divider,
                MenuRow::Unpin { enabled: false },
            ]
        );
        // A favourite that is not running: only the pin row.
        assert_eq!(menu(&m.items[1]).unwrap(), vec![MenuRow::Unpin { enabled: false }]);
        // An unpinned running app offers Pin.
        let m = derive(&registry(), &[], &[win(1, "play", false)], &Model::default(), 0);
        assert!(menu(&m.items[1]).unwrap().contains(&MenuRow::Pin { enabled: false }));
    }

    #[test]
    fn minimize_all_is_offered_only_when_something_is_not_minimized() {
        let mut w = win(1, "play", false);
        w.state = WindowState::Minimized;
        let m = derive(&registry(), &[], &[w], &Model::default(), 0);
        let rows = menu(&m.items[1]).unwrap();
        assert!(!rows.iter().any(|r| matches!(r, MenuRow::MinimizeAll(_))));
        assert!(rows.iter().any(|r| matches!(r, MenuRow::CloseAll(_))));
    }
}
