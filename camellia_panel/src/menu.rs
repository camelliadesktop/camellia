// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! E2: the system menu's pure model.
//!
//! Held apart from the view because *what is in the menu* and *which page is
//! showing* are the only things here worth testing, and neither needs a
//! renderer.
//!
//! **Nesting is a drill-down, not a fly-out**, and that is a deliberate choice
//! rather than a limitation. A fly-out submenu would have to leave the popup's
//! 360x300 bounds, which on Camellia means a **second popup** anchored to the
//! first -- a chain, which A8 phase 3 supports and which has never been
//! exercised. That is a good future test and a bad way to ship a first menu:
//! it doubles the surfaces, the dismissal paths and the placement arithmetic
//! for a submenu of three items. Drilling in and back is one popup and reads
//! correctly at this width.

use camellia_l10n::fl;
use winit_fuchsia_runtime::shell::SessionVerb;

/// Which page of the menu is showing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Page {
    #[default]
    Root,
    /// F7: "Restart now?" / "Shut down now?" -- Restart and Shut Down ask
    /// once before closing every app.
    Confirm(Action),
    /// F7: `action` (Log Out, Restart, Shut Down) stopped because an app
    /// declined to close. Opened by the refusal, never by a row.
    AppsStillOpen(Action),
}

/// What a menu row does when pressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Entry {
    /// A leaf action.
    Action(Action),
    /// Descend into a page.
    Open(Page),
    /// A horizontal rule. Carries no action.
    Divider,
    /// F7: the confirmed action, unforced ("Restart" on "Restart now?").
    Confirm(Action),
    /// F7: the action again, closing apps that declined ("... Anyway").
    Anyway(Action),
    /// F7: close the menu, do nothing.
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    About,
    SystemSettings,
    /// P5: the Store, launched by the window manager as Settings is.
    Store,
    Restart,
    Shutdown,
    LockScreen,
    /// F7: end the session (`Session.Logout`).
    LogOut,
    /// E4: toggle the launcher. Replaced the hard-coded Apps page: the
    /// application list is the library now, and the launcher lists it.
    Launcher,
}

/// One row: an icon name from the routed `/icons` set (K1), a label, and what
/// it does. Every name here was checked against the packaged icon list --
/// libcosmic renders a **blank** for a name it cannot find, so a typo is
/// invisible rather than loud.
pub struct Row {
    pub icon: &'static str,
    pub label: String,
    pub entry: Entry,
}

fn row(icon: &'static str, label: String, entry: Entry) -> Row {
    Row { icon, label, entry }
}

fn divider() -> Row {
    Row { icon: "", label: String::new(), entry: Entry::Divider }
}

/// The rows of one page.
pub fn rows(page: Page) -> Vec<Row> {
    match page {
        Page::Root => vec![
            row("help-about-symbolic", fl!("about-camellia"), Entry::Action(Action::About)),
            divider(),
            row(
                "preferences-system-symbolic",
                fl!("system-settings"),
                Entry::Action(Action::SystemSettings),
            ),
            row("camellia-store-symbolic", fl!("application-store"), Entry::Action(Action::Store)),
            row("camellia-logo-symbolic", fl!("launcher"), Entry::Action(Action::Launcher)),
            divider(),
            // F7: no Sleep until suspend is proven on x64 (f7 §1).
            // The ellipsis says a question follows (`Page::Confirm`).
            row("system-reboot-symbolic", fl!("restart-ask"), Entry::Action(Action::Restart)),
            row("system-shutdown-symbolic", fl!("shut-down-ask"), Entry::Action(Action::Shutdown)),
            divider(),
            row(
                "system-lock-screen-symbolic",
                fl!("lock-screen"),
                Entry::Action(Action::LockScreen),
            ),
            row("system-log-out-symbolic", fl!("log-out"), Entry::Action(Action::LogOut)),
        ],
        // Cancel first: the safe choice is the one nearest the pointer.
        Page::Confirm(action) => vec![
            row("window-close-symbolic", fl!("cancel"), Entry::Cancel),
            divider(),
            match action {
                Action::Restart => {
                    row("system-reboot-symbolic", fl!("restart"), Entry::Confirm(action))
                }
                _ => row("system-shutdown-symbolic", fl!("shut-down"), Entry::Confirm(action)),
            },
        ],
        Page::AppsStillOpen(action) => vec![
            row("window-close-symbolic", fl!("cancel"), Entry::Cancel),
            divider(),
            match action {
                Action::LogOut => {
                    row("system-log-out-symbolic", fl!("log-out-anyway"), Entry::Anyway(action))
                }
                Action::Restart => {
                    row("system-reboot-symbolic", fl!("restart-anyway"), Entry::Anyway(action))
                }
                _ => {
                    row("system-shutdown-symbolic", fl!("shut-down-anyway"), Entry::Anyway(action))
                }
            },
        ],
    }
}

/// F7: the page an action asks on first, if any: Restart and Shut Down
/// close every app, so they ask once (Lock closes nothing, and Log Out is
/// as easily undone as it is done).
pub fn confirm_page(action: Action) -> Option<Page> {
    match action {
        Action::Restart | Action::Shutdown => Some(Page::Confirm(action)),
        _ => None,
    }
}

/// F7: the session verb an action sends, unforced (after its confirmation,
/// if it has one); `None` for an action that is not one.
pub fn session_verb(action: Action) -> Option<SessionVerb> {
    match action {
        Action::LockScreen => Some(SessionVerb::Lock),
        Action::LogOut => Some(SessionVerb::Logout { force: false }),
        Action::Restart => Some(SessionVerb::Restart { force: false }),
        Action::Shutdown => Some(SessionVerb::PowerOff { force: false }),
        _ => None,
    }
}

/// F7: the page a refused verb opens: only an app that declined to close
/// asks the user, and only for a verb that closes apps.
pub fn refusal_page(verb: SessionVerb) -> Option<Page> {
    match verb {
        SessionVerb::Lock => None,
        SessionVerb::Logout { force: false } => Some(Page::AppsStillOpen(Action::LogOut)),
        SessionVerb::Restart { force: false } => Some(Page::AppsStillOpen(Action::Restart)),
        SessionVerb::PowerOff { force: false } => Some(Page::AppsStillOpen(Action::Shutdown)),
        // A forced verb closes everything; a refusal then is not the apps.
        _ => None,
    }
}

/// The menu's fixed metrics, logical pixels. Rows are given an explicit
/// height so the popup's size is arithmetic rather than measured: the only
/// measurement primitive (`container::visible_bounds`) misbehaves inside a
/// scrollable in the fork (A8 SS17.9), and a measured size would cost one
/// frame at the wrong height anyway.
pub const ROW_H: u32 = 36;
pub const DIVIDER_H: u32 = 1;
pub const ROW_SPACING: u32 = 2;
/// `theme::spacing().space_xxs`, the container's padding.
pub const PADDING: u32 = 4;
/// The placeholder shown by an empty page.
pub const EMPTY_H: u32 = 44;

/// The popup height a page needs: its heading (a row and a divider) when it
/// has one, every row at its fixed height, the spacing between them, and the
/// container's padding.
pub fn height(page: Page) -> u32 {
    let rows = rows(page);
    let mut items: Vec<u32> = Vec::new();
    if title(page).is_some() {
        items.push(ROW_H);
        items.push(DIVIDER_H);
    }
    if rows.is_empty() {
        items.push(EMPTY_H);
    }
    for r in &rows {
        items.push(if r.entry == Entry::Divider { DIVIDER_H } else { ROW_H });
    }
    let n = items.len() as u32;
    items.iter().sum::<u32>() + ROW_SPACING * n.saturating_sub(1) + 2 * PADDING
}

/// The page's heading, or `None` for the root (which needs none).
pub fn title(page: Page) -> Option<String> {
    match page {
        Page::Root => None,
        Page::Confirm(Action::Restart) => Some(fl!("restart-question")),
        Page::Confirm(_) => Some(fl!("shut-down-question")),
        Page::AppsStillOpen(_) => Some(fl!("apps-open")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all_pages() -> Vec<Page> {
        let mut pages = vec![Page::Root];
        pages.extend([Action::LogOut, Action::Restart, Action::Shutdown].map(Page::AppsStillOpen));
        pages.extend([Action::Restart, Action::Shutdown].map(Page::Confirm));
        pages
    }

    #[test]
    fn height_counts_rows_dividers_heading_and_padding() {
        // Root: 8 rows, 3 dividers, no heading.
        assert_eq!(height(Page::Root), 8 * ROW_H + 3 * DIVIDER_H + 10 * ROW_SPACING + 2 * PADDING);
        // F7: a heading (row + divider), two rows and a divider.
        assert_eq!(
            height(Page::AppsStillOpen(Action::Restart)),
            3 * ROW_H + 2 * DIVIDER_H + 4 * ROW_SPACING + 2 * PADDING
        );
    }

    #[test]
    fn the_root_page_has_the_operators_items_in_order() {
        let labels: Vec<String> = rows(Page::Root)
            .into_iter()
            .map(|r| if r.entry == Entry::Divider { "---".into() } else { r.label })
            .collect();
        assert_eq!(
            labels,
            vec![
                "About Camellia",
                "---",
                "System Settings",
                "Application Store",
                "Launcher",
                "---",
                "Restart\u{2026}",
                "Shut Down\u{2026}",
                "---",
                "Lock Screen",
                "Log Out",
            ]
        );
    }

    #[test]
    fn every_row_that_acts_has_an_icon_and_a_label() {
        for page in all_pages() {
            for r in rows(page) {
                if r.entry == Entry::Divider {
                    continue;
                }
                assert!(!r.icon.is_empty(), "{:?} row {:?} has no icon", page, r.label);
                assert!(!r.label.is_empty(), "{page:?} has a row with no label");
            }
        }
    }

    #[test]
    fn a_divider_never_carries_an_action() {
        // The view maps `Entry::Divider` to a rule and everything else to a
        // button; a divider that carried an action would be a pressable line.
        for page in all_pages() {
            for r in rows(page) {
                if r.entry == Entry::Divider {
                    assert!(r.label.is_empty() && r.icon.is_empty());
                }
            }
        }
    }

    #[test]
    fn no_page_begins_or_ends_with_a_divider() {
        // A leading or trailing rule reads as a rendering bug.
        for page in all_pages() {
            let rows = rows(page);
            if let (Some(first), Some(last)) = (rows.first(), rows.last()) {
                assert_ne!(first.entry, Entry::Divider, "{page:?}");
                assert_ne!(last.entry, Entry::Divider, "{page:?}");
            }
        }
    }

    #[test]
    fn every_nested_page_is_reachable_and_titled() {
        let opened: Vec<Page> = rows(Page::Root)
            .iter()
            .filter_map(|r| match r.entry {
                Entry::Open(p) => Some(p),
                _ => None,
            })
            .collect();
        // E4 removed the last nested page (Recent Items: the launcher lists
        // applications now); the machinery stays for the next one.
        assert!(opened.is_empty());
        for p in opened {
            assert!(title(p).is_some(), "{p:?} has no heading to go back from");
        }
    }

    #[test]
    fn the_launcher_row_replaced_the_apps_page() {
        let root = rows(Page::Root);
        assert!(
            root.iter()
                .any(|r| r.label == "Launcher" && r.entry == Entry::Action(Action::Launcher))
        );
        assert!(!root.iter().any(|r| r.label == "Apps"));
    }

    /// F7: every power and session row sends its verb, unforced; nothing
    /// else does.
    #[test]
    fn the_session_rows_send_their_verbs() {
        let verbs: Vec<(String, SessionVerb)> = rows(Page::Root)
            .into_iter()
            .filter_map(|r| match r.entry {
                Entry::Action(a) => session_verb(a).map(|v| (r.label, v)),
                _ => None,
            })
            .collect();
        assert_eq!(
            verbs,
            [
                ("Restart\u{2026}".to_string(), SessionVerb::Restart { force: false }),
                ("Shut Down\u{2026}".to_string(), SessionVerb::PowerOff { force: false }),
                ("Lock Screen".to_string(), SessionVerb::Lock),
                ("Log Out".to_string(), SessionVerb::Logout { force: false }),
            ]
        );
    }

    /// F7: Restart and Shut Down ask first -- Cancel, then the action,
    /// unforced -- and nothing else does.
    #[test]
    fn restart_and_shut_down_ask_first() {
        for action in [Action::Restart, Action::Shutdown] {
            let page = confirm_page(action).unwrap();
            assert_eq!(page, Page::Confirm(action));
            assert!(title(page).is_some_and(|t| t.ends_with("now?")));
            let acting: Vec<Entry> =
                rows(page).iter().map(|r| r.entry).filter(|e| *e != Entry::Divider).collect();
            assert_eq!(acting, [Entry::Cancel, Entry::Confirm(action)]);
            assert_eq!(height(page), height(Page::AppsStillOpen(action)));
        }
        for action in [Action::LockScreen, Action::LogOut, Action::About, Action::Launcher] {
            assert_eq!(confirm_page(action), None, "{action:?}");
        }
    }

    /// F7: an unforced verb that closes apps asks again, with Cancel first
    /// and the forced verb second; Lock and forced verbs never ask.
    #[test]
    fn a_refusal_asks_once_and_anyway_forces() {
        for action in [Action::LogOut, Action::Restart, Action::Shutdown] {
            let verb = session_verb(action).unwrap();
            let page = refusal_page(verb).unwrap();
            assert_eq!(page, Page::AppsStillOpen(action));
            assert!(title(page).is_some());
            let acting: Vec<Entry> =
                rows(page).iter().map(|r| r.entry).filter(|e| *e != Entry::Divider).collect();
            assert_eq!(acting, [Entry::Cancel, Entry::Anyway(action)]);
            assert!(refusal_page(verb.forced()).is_none(), "{action:?} forced never asks");
        }
        assert!(refusal_page(SessionVerb::Lock).is_none());
    }

    #[test]
    fn sleep_is_hidden() {
        assert!(!rows(Page::Root).iter().any(|r| r.label == "Sleep"));
    }
}
