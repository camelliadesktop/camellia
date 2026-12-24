// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! F0: the panel's applets -- which exist, and which the bar shows where.
//!
//! **The catalogue is the only place an applet is named in Rust.** Each name
//! is a static child of this component (`meta/camellia_panel.cml`), whose
//! URL and capabilities the manifest decides; a test holds the two to each
//! other. A setting can therefore choose *which* of these show and where,
//! and nothing else: it cannot name a component (SEC1, F0 §6).
//!
//! Pure: the layout from a configuration document, and what a change of
//! layout starts and stops. See //src/camellia/documentation/f0_applet_groundwork.md.

use serde::Deserialize;

/// Where in the bar an applet goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Zone {
    /// After the panel's own system menu and workspace indicator.
    Start,
    /// Centred on the bar.
    Center,
    /// At the right end, after the keyboard-layout indicator.
    End,
}

/// One applet the panel can host.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Applet {
    /// Its static child's name.
    pub name: &'static str,
    /// The slot it fills, logical pixels.
    pub width: f32,
    /// Where it goes when no setting says.
    pub zone: Zone,
    /// Shown when no setting names its zone; `false` for an applet an
    /// account turns on (M1's monitor).
    pub shown: bool,
}

/// Every applet the panel can host (F0 §2.1). Widths are the slots, sized to
/// their content -- a 16-pixel icon with 6 pixels either side (28), the
/// battery glyph (32), the bell and its "9+" badge (36) -- so the bar's icons sit
/// close together, macOS-style (the panel adds `APPLET_SPACING`).
pub const CATALOGUE: &[Applet] = &[
    // A20a: the clock and its calendar.
    Applet { name: "clock", width: 240.0, zone: Zone::Center, shown: true },
    // F10: the mode, tiling, keep the screen on.
    Applet { name: "display", width: 28.0, zone: Zone::End, shown: true },
    // F5: the volume; its popup's slider, mute and output.
    Applet { name: "audio", width: 28.0, zone: Zone::End, shown: true },
    // F4: the network status; its popup's interfaces and (F4b) Wi-Fi.
    Applet { name: "network", width: 28.0, zone: Zone::End, shown: true },
    // F3: the battery, or mains.
    Applet { name: "power", width: 32.0, zone: Zone::End, shown: true },
    // E5: the bell, whose toasts hang under it.
    Applet { name: "notifications", width: 36.0, zone: Zone::End, shown: true },
    // M1: CPU over memory, two sparklines; off until an account turns it on.
    Applet { name: "monitor", width: 48.0, zone: Zone::End, shown: false },
];

/// The applet the end zone always ends with (operator, 2026-11-26): the bell
/// is the bar's last item, wherever a setting lists it in `end`.
pub const LAST: &str = "notifications";

/// The slot height, logical pixels: inset in the 36-pixel bar.
pub const SLOT_HEIGHT: f32 = 28.0;

pub fn find(name: &str) -> Option<&'static Applet> {
    CATALOGUE.iter().find(|a| a.name == name)
}

/// F8: an installed app's applet, as the Library declares it: named by its
/// app id (interned, [`intern`]), shown behind the `panel.applet`
/// permission, which the app host checks when it is embedded.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Installed {
    pub name: &'static str,
    pub width: f32,
}

/// Where an applet comes from: one of this panel's static children, or an
/// installed app's (the app host starts it in the user layer).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Builtin,
    App,
}

/// An applet's width and source, from the catalogue or the installed list.
pub fn lookup(name: &str, installed: &[Installed]) -> Option<(f32, Source)> {
    find(name)
        .map(|a| (a.width, Source::Builtin))
        .or_else(|| installed.iter().find(|i| i.name == name).map(|i| (i.width, Source::App)))
}

/// F8: an app id as a `&'static str`, so an installed applet is named as a
/// catalogue one is. Interned once per distinct id: bounded by the apps
/// installed while the panel runs (it is relaunched with each account).
pub fn intern(name: &str) -> &'static str {
    static NAMES: std::sync::Mutex<Vec<&'static str>> = std::sync::Mutex::new(Vec::new());
    let mut names = NAMES.lock().unwrap();
    if let Some(n) = names.iter().find(|n| **n == name) {
        return n;
    }
    let n: &'static str = Box::leak(name.to_string().into_boxed_str());
    names.push(n);
    n
}

/// What the bar shows: applet names per zone, in order, each known and
/// each once.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Layout {
    pub start: Vec<&'static str>,
    pub center: Vec<&'static str>,
    pub end: Vec<&'static str>,
    /// F8: installed applets no setting places, in the right group *before*
    /// the keyboard layout and the end zone (operator, 2026-11-26): a new
    /// applet comes first, the system's own stay where they are.
    pub leading: Vec<&'static str>,
}

impl Layout {
    /// The catalogue's own placement: every applet shown by default, in its
    /// default zone.
    pub fn defaults() -> Layout {
        let zone =
            |z: Zone| CATALOGUE.iter().filter(|a| a.shown && a.zone == z).map(|a| a.name).collect();
        Layout {
            start: zone(Zone::Start),
            center: zone(Zone::Center),
            end: zone(Zone::End),
            leading: Vec::new(),
        }
    }

    pub fn zone(&self, zone: Zone) -> &[&'static str] {
        match zone {
            Zone::Start => &self.start,
            Zone::Center => &self.center,
            Zone::End => &self.end,
        }
    }

    /// Every applet shown, in no particular order.
    pub fn shown(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.start.iter().chain(&self.center).chain(&self.end).chain(&self.leading).copied()
    }

    pub fn contains(&self, name: &str) -> bool {
        self.shown().any(|n| n == name)
    }
}

impl Layout {
    /// SEC3 §7: this layout without `names` (the overflowed applets).
    pub fn without(&self, names: &[&'static str]) -> Layout {
        let keep =
            |v: &Vec<&'static str>| v.iter().copied().filter(|n| !names.contains(n)).collect();
        Layout {
            start: keep(&self.start),
            center: keep(&self.center),
            end: keep(&self.end),
            leading: keep(&self.leading),
        }
    }
}

/// SEC3 §7: the share of the bar installed apps' applets may take, together.
pub const INSTALLED_SHARE: f32 = 1.0 / 3.0;

/// SEC3 §7: the `<<` button that opens the overflow, logical pixels; it
/// counts in the share when there is an overflow.
pub const OVERFLOW_BUTTON_WIDTH: f32 = 28.0;

/// SEC3 §7: the installed applets that do not fit in their share of a bar
/// `bar_width` wide, in bar order (start, centre, the unplaced, end). Those
/// that fit stay; from the first that does not, the rest overflow, so the
/// order holds. Built-in applets never overflow. Nothing overflows before
/// the bar's width is known (0).
pub fn overflow(
    layout: &Layout,
    installed: &[Installed],
    bar_width: f32,
    spacing: f32,
) -> Vec<&'static str> {
    if bar_width <= 0.0 {
        return Vec::new();
    }
    let order: Vec<(&'static str, f32)> = layout
        .start
        .iter()
        .chain(&layout.center)
        .chain(&layout.leading)
        .chain(&layout.end)
        .filter_map(|n| installed.iter().find(|i| i.name == *n).map(|i| (i.name, i.width)))
        .collect();
    let budget = bar_width * INSTALLED_SHARE;
    let total: f32 = order.iter().map(|(_, w)| w + spacing).sum();
    if total <= budget {
        return Vec::new();
    }
    let mut used = OVERFLOW_BUTTON_WIDTH + spacing;
    let mut out = Vec::new();
    for (name, width) in order {
        if out.is_empty() && used + width + spacing <= budget {
            used += width + spacing;
        } else {
            out.push(name);
        }
    }
    out
}

/// The `panel.applets` section as written: names, unchecked.
#[derive(Deserialize, Default)]
struct Section {
    start: Option<Vec<String>>,
    center: Option<Vec<String>>,
    end: Option<Vec<String>>,
    /// F9: applets turned off in Settings. Only an installed one needs
    /// saying (a catalogue applet is off by being in no zone): it keeps it
    /// out of `leading`.
    off: Option<Vec<String>>,
}

#[derive(Deserialize, Default)]
struct Panel {
    #[serde(default)]
    applets: Option<Section>,
}

#[derive(Deserialize, Default)]
struct Document {
    #[serde(default)]
    panel: Panel,
}

/// The layout a configuration document asks for.
#[derive(Debug, PartialEq, Eq)]
pub struct Parsed {
    pub layout: Layout,
    /// Names dropped: unknown to the catalogue, or already shown.
    pub dropped: Vec<String>,
    /// The document did not parse (the layout is then the defaults).
    pub error: Option<String>,
}

/// The layout from a whole configuration document (`camellia.settings.
/// Config`). A missing section, or a missing zone in it, is the catalogue's
/// placement for that zone; an empty list is empty. A name is kept only if
/// the catalogue or `installed` has it and no earlier zone or entry did
/// (start, then center, then end). F8: an installed applet the document does
/// not mention goes in `leading`, before the keyboard layout -- granting
/// places it -- unless `off` names it (F9). The bell always ends the end
/// zone ([`LAST`]).
pub fn parse(document: &str, installed: &[Installed]) -> Parsed {
    let parsed: Result<Document, _> = ron::Options::default()
        .with_default_extension(ron::extensions::Extensions::IMPLICIT_SOME)
        .from_str(document);
    let (section, error) = match parsed {
        Ok(doc) => (doc.panel.applets.unwrap_or_default(), None),
        Err(e) => (Section::default(), Some(e.to_string())),
    };
    let defaults = Layout::defaults();
    let mut seen: Vec<&'static str> = Vec::new();
    let mut dropped = Vec::new();
    let mut zone = |asked: Option<Vec<String>>, fallback: &[&'static str]| -> Vec<&'static str> {
        let asked = asked.unwrap_or_else(|| fallback.iter().map(|n| n.to_string()).collect());
        let mut out = Vec::new();
        for name in asked {
            let known = find(&name)
                .map(|a| a.name)
                .or_else(|| installed.iter().find(|i| i.name == name).map(|i| i.name));
            match known {
                Some(n) if !seen.contains(&n) => {
                    seen.push(n);
                    out.push(n);
                }
                _ => dropped.push(name),
            }
        }
        out
    };
    let start = zone(section.start, &defaults.start);
    let center = zone(section.center, &defaults.center);
    let mut end = zone(section.end, &defaults.end);
    // The bell is the bar's last item, wherever `end` lists it.
    if let Some(i) = end.iter().position(|n| *n == LAST) {
        let last = end.remove(i);
        end.push(last);
    }
    let off = section.off.unwrap_or_default();
    let leading = installed
        .iter()
        .map(|i| i.name)
        .filter(|n| !seen.contains(n) && !off.iter().any(|o| o == n))
        .collect();
    Parsed { layout: Layout { start, center, end, leading }, dropped, error }
}

/// What a change of layout starts and stops. A move between zones, or a
/// reorder, is neither: the applet keeps running and its slot moves.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Changes {
    pub start: Vec<&'static str>,
    pub stop: Vec<&'static str>,
}

pub fn diff(old: &Layout, new: &Layout) -> Changes {
    Changes {
        start: new.shown().filter(|n| !old.contains(n)).collect(),
        stop: old.shown().filter(|n| !new.contains(n)).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_doc(document: &str) -> Parsed {
        parse(document, &[])
    }

    fn layout(start: &[&'static str], center: &[&'static str], end: &[&'static str]) -> Layout {
        Layout {
            start: start.to_vec(),
            center: center.to_vec(),
            end: end.to_vec(),
            leading: Vec::new(),
        }
    }

    #[test]
    fn the_defaults_are_todays_bar() {
        assert_eq!(
            Layout::defaults(),
            layout(&[], &["clock"], &["display", "audio", "network", "power", "notifications"])
        );
        let p = parse_doc("(theme: ())");
        assert_eq!(p, Parsed { layout: Layout::defaults(), dropped: vec![], error: None });
    }

    #[test]
    fn the_section_places_and_orders() {
        let p = parse_doc(
            r#"(panel: (applets: (start: ["notifications"], center: [], end: ["clock"])))"#,
        );
        assert_eq!(p.layout, layout(&["notifications"], &[], &["clock"]));
        assert!(p.dropped.is_empty());
    }

    #[test]
    fn an_empty_list_is_empty_and_a_missing_zone_is_the_default() {
        let p = parse_doc(r#"(panel: (applets: (center: [])))"#);
        assert_eq!(
            p.layout,
            layout(&[], &[], &["display", "audio", "network", "power", "notifications"])
        );
    }

    #[test]
    fn unknown_and_repeated_names_are_dropped_and_reported() {
        let p = parse_doc(
            r#"(panel: (applets: (start: ["clock", "fuchsia-pkg://evil#meta/x.cm"], center: ["clock"], end: ["notifications", "notifications"])))"#,
        );
        assert_eq!(p.layout, layout(&["clock"], &[], &["notifications"]));
        assert_eq!(p.dropped, ["fuchsia-pkg://evil#meta/x.cm", "clock", "notifications"]);
    }

    /// The bell ends the bar wherever a setting lists it in `end`.
    #[test]
    fn the_bell_is_always_last_in_the_end_zone() {
        let p = parse_doc(r#"(panel: (applets: (end: ["notifications", "audio", "power"])))"#);
        assert_eq!(p.layout.end, ["audio", "power", "notifications"]);
        let elsewhere = parse_doc(r#"(panel: (applets: (start: ["notifications"])))"#);
        assert_eq!(
            elsewhere.layout.start,
            ["notifications"],
            "outside `end` it goes where it is put"
        );
    }

    #[test]
    fn a_document_that_does_not_parse_is_the_defaults() {
        let p = parse_doc("(panel: (applets: (start: 7)))");
        assert_eq!(p.layout, Layout::defaults());
        assert!(p.error.is_some());
    }

    #[test]
    fn a_move_or_reorder_starts_and_stops_nothing() {
        let a = layout(&[], &["clock"], &["notifications"]);
        let b = layout(&["notifications", "clock"], &[], &[]);
        assert_eq!(diff(&a, &b), Changes::default());
    }

    #[test]
    fn showing_and_hiding_start_and_stop_only_those() {
        let both = layout(&[], &["clock"], &["notifications"]);
        let bell = layout(&[], &[], &["notifications"]);
        assert_eq!(diff(&both, &bell), Changes { start: vec![], stop: vec!["clock"] });
        assert_eq!(diff(&bell, &both), Changes { start: vec!["clock"], stop: vec![] });
        assert_eq!(diff(&Layout::default(), &both).start, ["clock", "notifications"]);
    }

    /// F8: an installed applet is placed by name like a catalogue one, and
    /// one the setting does not mention goes at the end of the bar.
    #[test]
    fn installed_applets_are_named_by_app_id_and_appended_when_unmentioned() {
        let weather = Installed { name: intern("org.example.Weather"), width: 96.0 };
        let cpu = Installed { name: intern("org.example.Cpu"), width: 48.0 };
        let both = [weather, cpu];
        let p = parse(r#"(panel: (applets: (start: ["org.example.Cpu"])))"#, &both);
        assert_eq!(p.layout.start, ["org.example.Cpu"]);
        assert_eq!(p.layout.end, ["display", "audio", "network", "power", "notifications"]);
        assert_eq!(
            p.layout.leading,
            ["org.example.Weather"],
            "unplaced: before the keyboard layout"
        );
        assert!(p.dropped.is_empty());
        let none = parse("(panel: ())", &both);
        assert_eq!(none.layout.leading, ["org.example.Weather", "org.example.Cpu"]);
        assert!(none.layout.contains("org.example.Cpu"));
        let placed = parse(r#"(panel: (applets: (end: ["org.example.Cpu", "audio"])))"#, &both);
        assert_eq!(
            placed.layout.end,
            ["org.example.Cpu", "audio"],
            "a placed one stays where it is put"
        );
        let gone = parse(r#"(panel: (applets: (end: ["org.example.Gone"])))"#, &both);
        assert_eq!(gone.dropped, ["org.example.Gone"], "an app id with no declared applet");
        assert_eq!(lookup("org.example.Weather", &both), Some((96.0, Source::App)));
        assert_eq!(lookup("clock", &both), Some((240.0, Source::Builtin)));
        assert_eq!(lookup("org.example.Gone", &both), None);
        assert!(std::ptr::eq(intern("org.example.Cpu"), cpu.name), "interned once");
    }

    /// SEC3 §7: installed applets beyond a third of the bar overflow, in
    /// order, with room kept for the `<<` button; built-in ones never do.
    #[test]
    fn installed_applets_beyond_a_third_of_the_bar_overflow() {
        let narrow = Installed { name: intern("org.example.Narrow"), width: 72.0 };
        let wide = |n: &str| Installed { name: intern(n), width: 240.0 };
        let installed =
            [narrow, wide("org.example.A"), wide("org.example.B"), wide("org.example.C")];
        let mut layout = Layout::defaults();
        layout.leading = installed.iter().map(|i| i.name).collect();
        // 1920 / 3 = 640: 72 + 240 + 240 and the button fit (596), a third
        // 240 does not.
        assert_eq!(overflow(&layout, &installed, 1920.0, 4.0), ["org.example.C"]);
        assert!(overflow(&layout, &installed[..3], 1920.0, 4.0).is_empty(), "all fit: no button");
        assert_eq!(
            overflow(&layout, &installed, 960.0, 4.0),
            ["org.example.A", "org.example.B", "org.example.C"]
        );
        assert!(overflow(&layout, &installed, 0.0, 4.0).is_empty(), "width unknown yet");
        // Order holds: a narrow one after an overflowed wide one overflows too.
        let mut later = Layout::defaults();
        later.leading =
            vec![installed[1].name, installed[2].name, installed[3].name, installed[0].name];
        assert_eq!(
            overflow(&later, &installed, 1920.0, 4.0),
            ["org.example.C", "org.example.Narrow"]
        );
        let shown = layout.without(&["org.example.C"]);
        assert!(
            !shown.contains("org.example.C")
                && shown.contains("org.example.B")
                && shown.contains("notifications")
        );
    }

    /// F9: an installed applet turned off is not placed for being unmentioned.
    #[test]
    fn an_installed_applet_turned_off_is_not_placed() {
        let weather = Installed { name: intern("org.example.Weather"), width: 96.0 };
        let p = parse(r#"(panel: (applets: (off: ["org.example.Weather", "audio"])))"#, &[weather]);
        assert!(p.layout.leading.is_empty());
        assert!(!p.layout.contains("org.example.Weather"));
        assert!(
            p.layout.contains("audio"),
            "a catalogue applet is off by being in no zone, not by `off`"
        );
    }

    /// The catalogue and the manifest name the same applets: every entry is
    /// a static child, and every static child is an entry.
    #[test]
    fn the_catalogue_is_the_manifests_children() {
        let manifest = camellia_cml::Manifest::parse(include_str!("../meta/camellia_panel.cml"));
        let mut children: Vec<String> = manifest.children().into_iter().map(|(n, _)| n).collect();
        children.sort();
        let mut names: Vec<String> = CATALOGUE.iter().map(|a| a.name.to_string()).collect();
        names.sort();
        assert_eq!(children, names);
    }

    /// F0 §4: each applet is offered its own capabilities and none of
    /// another's; none is offered the session's verbs.
    #[test]
    fn each_applet_is_offered_only_its_own() {
        let manifest = camellia_cml::Manifest::parse(include_str!("../meta/camellia_panel.cml"));
        let only = |capability: &str, child: &str| {
            assert_eq!(manifest.targets_of(capability), [format!("#{child}")], "{capability}");
        };
        only("camellia.notifications.Notifications", "notifications");
        only("fuchsia.settings.Audio", "audio");
        only("fuchsia.media.AudioDeviceEnumerator", "audio");
        only("camellia.settings.ModeManager", "display");
        only("camellia.window.DesktopControl", "display");
        only("fuchsia.net.interfaces.State", "network");
        only("fuchsia.net.reachability.Monitor", "network");
        only("fuchsia.wlan.policy.ClientProvider", "network");
        only("fuchsia.power.battery.BatteryManager", "power");
        only("camellia.accounts.UserState.clock", "clock");
        only("fuchsia.kernel.Stats", "monitor");
        only("fuchsia.memorypressure.Provider", "monitor");
        for child in CATALOGUE {
            let offered = manifest.offered_to(&format!("#{}", child.name));
            // N1: every applet's language and time zone.
            for shared in ["fuchsia.intl.PropertyProvider", "tzdata-zoneinfo"] {
                assert!(offered.iter().any(|c| c == shared), "{}: {shared}", child.name);
            }
            assert!(!offered.iter().any(|c| c == "camellia.accounts.Session"), "{}", child.name);
            assert!(
                !offered.iter().any(|c| c == "camellia.window.WindowManager"),
                "{}",
                child.name
            );
        }
        assert!(manifest.collections().is_empty(), "no collection: F8 adds its own");
    }
}
