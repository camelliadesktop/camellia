// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! F9: Settings > Dock & Panel > Applets -- which of the panel's applets are
//! on, and their order, as `panel.applets`. Pure: the rows from the
//! configuration and the installed apps' applets, and the section a toggle
//! or a move writes.
//!
//! The rules are the panel's (`camellia_panel/src/applets.rs`, `parse`): a
//! zone the document does not give is the catalogue's; an installed applet
//! no zone mentions is shown first in the right group (`leading`, before
//! the keyboard layout) unless `off` names it; the bell is always last.
//! See //src/camellia/documentation/f9_applets_page.md.

use camellia_l10n::fl;
use ron::Value;

/// A zone of the bar, as the panel names it in `panel.applets`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Zone {
    Start,
    Center,
    End,
}

impl Zone {
    pub const ALL: [Zone; 3] = [Zone::Start, Zone::Center, Zone::End];

    pub fn title(self) -> String {
        match self {
            Zone::Start => fl!("left"),
            Zone::Center => fl!("centre"),
            Zone::End => fl!("right"),
        }
    }
}

/// The panel's own applets: its catalogue's names, default zones and
/// whether each is shown when no setting names its zone (a test holds them
/// to it), with the title the page shows.
pub const BUILTIN: &[(&str, fn() -> String, Zone, bool)] = &[
    ("clock", || fl!("applet-clock"), Zone::Center, true),
    ("display", || fl!("applet-display"), Zone::End, true),
    ("audio", || fl!("applet-volume"), Zone::End, true),
    ("network", || fl!("applet-network"), Zone::End, true),
    ("power", || fl!("applet-battery"), Zone::End, true),
    ("notifications", || fl!("applet-notifications"), Zone::End, true),
    // M1: off until turned on here.
    ("monitor", || fl!("applet-monitor"), Zone::End, false),
];

/// The applet the right group always ends with; it cannot move.
pub const LAST: &str = "notifications";

/// An installed app's applet: its app id and the app's name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installed {
    pub id: String,
    pub name: String,
}

/// `panel.applets` as the page edits it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Placement {
    pub start: Vec<String>,
    pub center: Vec<String>,
    pub end: Vec<String>,
    /// Installed applets shown for being unmentioned, first in the right
    /// group. Not written; a move that involves one writes them into `end`.
    pub leading: Vec<String>,
    /// Installed applets turned off.
    pub off: Vec<String>,
}

/// One row of the page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub name: String,
    pub title: String,
    pub on: bool,
    pub up: bool,
    pub down: bool,
}

fn builtin_zone(name: &str) -> Option<Zone> {
    BUILTIN.iter().find(|(n, _, _, _)| *n == name).map(|(_, _, z, _)| *z)
}

fn list(doc: Option<&Value>, path: &str) -> Option<Vec<String>> {
    doc.and_then(|d| crate::schema::get_string_list(d, path))
}

impl Placement {
    /// The placement the panel would show for `doc` (the effective
    /// configuration) with `installed`.
    pub fn read(doc: Option<&Value>, installed: &[Installed]) -> Placement {
        let known = |n: &String| builtin_zone(n).is_some() || installed.iter().any(|i| &i.id == n);
        let mut seen: Vec<String> = Vec::new();
        let mut zone = |z: Zone, key: &str| -> Vec<String> {
            let asked = list(doc, &format!("panel.applets.{key}")).unwrap_or_else(|| {
                BUILTIN
                    .iter()
                    .filter(|(_, _, d, shown)| *shown && *d == z)
                    .map(|(n, _, _, _)| n.to_string())
                    .collect()
            });
            let mut out = Vec::new();
            for n in asked {
                if known(&n) && !seen.contains(&n) {
                    seen.push(n.clone());
                    out.push(n);
                }
            }
            out
        };
        let start = zone(Zone::Start, "start");
        let center = zone(Zone::Center, "center");
        let mut end = zone(Zone::End, "end");
        if let Some(i) = end.iter().position(|n| n == LAST) {
            let last = end.remove(i);
            end.push(last);
        }
        let off: Vec<String> = list(doc, "panel.applets.off")
            .unwrap_or_default()
            .into_iter()
            .filter(|n| installed.iter().any(|i| &i.id == n) && !seen.contains(n))
            .collect();
        let leading = installed
            .iter()
            .map(|i| i.id.clone())
            .filter(|n| !seen.contains(n) && !off.contains(n))
            .collect();
        Placement { start, center, end, leading, off }
    }

    fn zone_mut(&mut self, z: Zone) -> &mut Vec<String> {
        match z {
            Zone::Start => &mut self.start,
            Zone::Center => &mut self.center,
            Zone::End => &mut self.end,
        }
    }

    /// The zone `name` is shown in, if it is shown.
    fn shown_in(&self, name: &str) -> Option<Zone> {
        if self.leading.iter().any(|n| n == name) {
            return Some(Zone::End);
        }
        Zone::ALL.into_iter().find(|z| match z {
            Zone::Start => self.start.iter().any(|n| n == name),
            Zone::Center => self.center.iter().any(|n| n == name),
            Zone::End => self.end.iter().any(|n| n == name),
        })
    }

    /// What the right group shows, in order: the unplaced installed applets,
    /// then `end`.
    fn right(&self) -> Vec<String> {
        self.leading.iter().chain(&self.end).cloned().collect()
    }

    /// The page's rows per zone: those shown, in order, then those off (in
    /// their default zone; an installed one's is the right), each zone only
    /// if it has a row.
    pub fn rows(&self, installed: &[Installed]) -> Vec<(Zone, Vec<Row>)> {
        let title = |n: &str| -> String {
            BUILTIN
                .iter()
                .find(|(b, _, _, _)| *b == n)
                .map(|(_, t, _, _)| t())
                .or_else(|| installed.iter().find(|i| i.id == n).map(|i| i.name.clone()))
                .unwrap_or_else(|| n.to_string())
        };
        let mut out = Vec::new();
        for z in Zone::ALL {
            let shown = match z {
                Zone::Start => self.start.clone(),
                Zone::Center => self.center.clone(),
                Zone::End => self.right(),
            };
            // Only the bell's predecessor is kept from moving down past it.
            let movable = shown.iter().filter(|n| *n != LAST).count();
            let mut rows: Vec<Row> = shown
                .iter()
                .enumerate()
                .map(|(i, n)| Row {
                    name: n.clone(),
                    title: title(n),
                    on: true,
                    up: n != LAST && i > 0,
                    down: n != LAST && i + 1 < movable,
                })
                .collect();
            let off_here = BUILTIN
                .iter()
                .filter(|(_, _, d, _)| *d == z)
                .map(|(n, _, _, _)| n.to_string())
                .chain(if z == Zone::End { self.off.clone() } else { Vec::new() })
                .filter(|n| self.shown_in(n).is_none());
            for n in off_here {
                rows.push(Row { title: title(&n), name: n, on: false, up: false, down: false });
            }
            if !rows.is_empty() {
                out.push((z, rows));
            }
        }
        out
    }

    /// Turns `name` on (at the end of its zone, before the bell) or off.
    pub fn toggle(&mut self, name: &str, on: bool, installed: &[Installed]) {
        let is_installed = installed.iter().any(|i| i.id == name);
        if on {
            if self.shown_in(name).is_some() {
                return;
            }
            if is_installed {
                // Back where a new applet goes: first in the right group.
                self.off.retain(|n| n != name);
                self.leading.push(name.to_string());
                return;
            }
            let Some(z) = builtin_zone(name) else { return };
            let zone = self.zone_mut(z);
            let at = if z == Zone::End && name != LAST {
                zone.iter().position(|n| n == LAST).unwrap_or(zone.len())
            } else {
                zone.len()
            };
            zone.insert(at, name.to_string());
        } else {
            for v in [&mut self.start, &mut self.center, &mut self.end, &mut self.leading] {
                v.retain(|n| n != name);
            }
            if is_installed && !self.off.iter().any(|n| n == name) {
                self.off.push(name.to_string());
            }
        }
    }

    /// Moves `name` one place up or down within its zone; never past the
    /// bell. A move involving an unplaced applet places them all in `end`.
    pub fn shift(&mut self, name: &str, up: bool) {
        let Some(z) = self.shown_in(name) else { return };
        if name == LAST {
            return;
        }
        let mut order = if z == Zone::End { self.right() } else { self.zone_mut(z).clone() };
        let Some(i) = order.iter().position(|n| n == name) else { return };
        let j = if up { i.checked_sub(1) } else { Some(i + 1) };
        let Some(j) = j.filter(|j| *j < order.len() && order[*j] != LAST) else { return };
        order.swap(i, j);
        if z == Zone::End {
            let lead = self.leading.len();
            if i.min(j) >= lead {
                // Both in `end`: the unplaced applets stay unplaced.
                self.end = order.split_off(lead);
                return;
            }
            self.leading.clear();
        }
        *self.zone_mut(z) = order;
    }

    /// The configuration fragment that writes this placement.
    pub fn fragment(&self) -> String {
        use crate::schema::literal_string_list as l;
        crate::schema::fragment(
            "panel.applets",
            &format!(
                "(start: {}, center: {}, end: {}, off: {})",
                l(&self.start),
                l(&self.center),
                l(&self.end),
                l(&self.off)
            ),
        )
    }
}

/// SEC3 §8: the placement last written, shown (and edited) in place of the
/// configuration's until the configuration reports it back or the write
/// fails, so two quick edits never undo each other.
#[derive(Clone, Debug, Default)]
pub struct Written(Option<Placement>);

impl Written {
    /// What the page shows and edits.
    pub fn shown(&self, configured: Placement) -> Placement {
        self.0.clone().unwrap_or(configured)
    }

    pub fn wrote(&mut self, placement: Placement) {
        self.0 = Some(placement);
    }

    /// The configuration changed: once it says what was written, it is the
    /// truth again.
    pub fn configured(&mut self, configured: &Placement) {
        if self.0.as_ref() == Some(configured) {
            self.0 = None;
        }
    }

    pub fn failed(&mut self) {
        self.0 = None;
    }
}

/// F8: the installed apps' applets, from the library.
pub fn installed_in(library: &camellia_apps::Library) -> Vec<Installed> {
    library
        .apps
        .iter()
        .filter(|a| a.applet.is_some())
        .map(|a| Installed { id: a.id.clone(), name: a.name.clone() })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(text: &str) -> Value {
        ron::from_str(text).unwrap()
    }

    fn weather() -> Vec<Installed> {
        vec![Installed { id: "org.example.Weather".into(), name: "Weather".into() }]
    }

    fn names(rows: &[Row]) -> Vec<(&str, bool)> {
        rows.iter().map(|r| (r.name.as_str(), r.on)).collect()
    }

    #[test]
    fn the_names_are_the_panels_catalogue() {
        let panel = include_str!("../../camellia_panel/src/applets.rs");
        let catalogue = panel.matches("Applet { name: \"").count();
        assert_eq!(catalogue, BUILTIN.len(), "every catalogue entry has a row");
        for (name, _, zone, shown) in BUILTIN {
            let z = match zone {
                Zone::Start => "Start",
                Zone::Center => "Center",
                Zone::End => "End",
            };
            assert!(panel.contains(&format!("name: \"{name}\", width:")), "{name}");
            assert!(
                panel.lines().any(|l| l.contains(&format!("name: \"{name}\""))
                    && l.contains(&format!("Zone::{z}"))),
                "{name} defaults to {z}"
            );
            assert!(
                panel.lines().any(|l| l.contains(&format!("name: \"{name}\""))
                    && l.contains(&format!("shown: {shown}"))),
                "{name} is shown by default: {shown}"
            );
        }
        assert!(panel.contains(&format!("pub const LAST: &str = \"{LAST}\"")));
    }

    #[test]
    fn the_packaged_defaults_read_as_the_bar_shows_them() {
        let defaults = doc(include_str!("../../camellia_settings/data/defaults.ron"));
        let p = Placement::read(Some(&defaults), &weather());
        assert_eq!(p.center, ["clock"]);
        assert_eq!(p.end, ["display", "audio", "network", "power", "notifications"]);
        assert_eq!(p.leading, ["org.example.Weather"], "a new applet comes first");
        let rows = p.rows(&weather());
        assert_eq!(rows.len(), 2, "no left group");
        assert_eq!(rows[1].0, Zone::End);
        let right = &rows[1].1;
        assert_eq!(right[0].title, "Weather");
        assert!(!right[0].up && right[0].down);
        assert!(right[4].up && !right[4].down, "the battery cannot pass the bell");
        assert!(!right[5].up && !right[5].down, "the bell is pinned");
    }

    #[test]
    fn turning_off_and_on() {
        let mut p = Placement::read(None, &weather());
        p.toggle("network", false, &weather());
        p.toggle("org.example.Weather", false, &weather());
        assert_eq!(p.end, ["display", "audio", "power", "notifications"]);
        assert_eq!(p.off, ["org.example.Weather"]);
        let right = &p.rows(&weather())[1].1;
        assert_eq!(
            names(right),
            [
                ("display", true),
                ("audio", true),
                ("power", true),
                ("notifications", true),
                ("network", false),
                ("monitor", false),
                ("org.example.Weather", false)
            ]
        );
        // Written and read back, it is the same.
        let fragment = p.fragment();
        assert_eq!(Placement::read(Some(&doc(&fragment)), &weather()), p);
        p.toggle("network", true, &weather());
        assert_eq!(
            p.end,
            ["display", "audio", "power", "network", "notifications"],
            "back before the bell"
        );
        p.toggle("org.example.Weather", true, &weather());
        assert_eq!(p.leading, ["org.example.Weather"]);
        assert!(p.off.is_empty());
        p.toggle("clock", false, &weather());
        assert!(p.center.is_empty());
        assert_eq!(
            names(&p.rows(&weather())[0].1),
            [("clock", false)],
            "an off clock keeps its centre row"
        );
    }

    #[test]
    fn moving_within_a_zone() {
        let mut p = Placement::read(None, &weather());
        p.shift("power", true);
        assert_eq!(p.end, ["display", "audio", "power", "network", "notifications"]);
        assert_eq!(p.leading, ["org.example.Weather"], "untouched by a move past it");
        p.shift("network", false);
        assert_eq!(
            p.end,
            ["display", "audio", "power", "network", "notifications"],
            "never past the bell"
        );
        p.shift("notifications", true);
        assert_eq!(p.end.last().unwrap(), "notifications");
        p.shift("display", true);
        assert!(p.leading.is_empty(), "a move in the right group places the new applet");
        assert_eq!(
            p.end,
            ["display", "org.example.Weather", "audio", "power", "network", "notifications"]
        );
        let written = Placement::read(Some(&doc(&p.fragment())), &weather());
        assert_eq!(written, p);
    }

    #[test]
    fn unknown_and_repeated_names_are_dropped() {
        let d = doc(
            r#"(panel: (applets: (start: ["audio", "gone"], end: ["audio", "power"], off: ["gone"])))"#,
        );
        let p = Placement::read(Some(&d), &[]);
        assert_eq!(p.start, ["audio"]);
        assert_eq!(p.end, ["power"]);
        assert!(p.off.is_empty());
    }

    /// SEC3 §8: a second edit before the first comes back builds on the
    /// first, not on the stale configuration.
    #[test]
    fn edits_build_on_what_was_written_until_it_comes_back() {
        let configured = Placement::read(None, &[]);
        let mut written = Written::default();
        let mut first = written.shown(configured.clone());
        first.toggle("network", false, &[]);
        written.wrote(first.clone());
        // The configuration has not caught up: the next edit starts here.
        let mut second = written.shown(configured.clone());
        assert_eq!(second, first);
        second.shift("power", true);
        written.wrote(second.clone());
        // The first write's echo is not the second: still waiting.
        written.configured(&first);
        assert_eq!(written.shown(configured.clone()), second);
        written.configured(&second);
        assert_eq!(
            written.shown(configured.clone()),
            configured,
            "the configuration is the truth again"
        );
        written.wrote(second);
        written.failed();
        assert_eq!(written.shown(configured.clone()), configured);
    }
}
