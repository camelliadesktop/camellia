// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! The keybinding editor's model: composed chords across the three WM maps
//! (`keybindings`, `tiling_keybindings`, `floating_keybindings`), grouped by
//! mode and category, and written back as one RON fragment.
//!
//! **Composed, never captured.** The window manager's interposer consumes
//! every `Mod` chord before any client sees it (A11, C6a §14): a "press the
//! new shortcut" button would close this window on `Mod+Q`.
//!
//! Pure: no widgets, no FIDL. `keyboard_page` renders it; `to_fragment` is
//! what `ConfigManager.Set` receives.

use camellia_l10n::fl;
use ron::Value;
use std::collections::BTreeMap;

/// The modifiers the WM's chord grammar knows, in display order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Modifier {
    Mod,
    Shift,
    Ctrl,
    Alt,
}

impl Modifier {
    pub const ALL: [Modifier; 4] = [Modifier::Mod, Modifier::Shift, Modifier::Ctrl, Modifier::Alt];

    pub fn label(self) -> &'static str {
        match self {
            Modifier::Mod => "Mod",
            Modifier::Shift => "Shift",
            Modifier::Ctrl => "Ctrl",
            Modifier::Alt => "Alt",
        }
    }
}

/// The keys the WM's `parse_key` accepts that make sense as a chord's key,
/// in the order the dropdown lists them.
pub const KEYS: &[&str] = &[
    "A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L", "M", "N", "O", "P", "Q", "R", "S",
    "T", "U", "V", "W", "X", "Y", "Z", "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "Space",
    "Tab", "Enter", "Escape", "Left", "Right", "Up", "Down", "Grave",
];

/// An action as the editor offers it: a fixed verb, or one that takes a
/// workspace number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Param {
    None,
    Workspace,
}

/// Which WM map a binding lives in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Shared,
    Tiling,
    Floating,
}

impl Scope {
    pub const ALL: [Scope; 3] = [Scope::Shared, Scope::Tiling, Scope::Floating];

    pub fn config_key(self) -> &'static str {
        match self {
            Scope::Shared => "keybindings",
            Scope::Tiling => "tiling_keybindings",
            Scope::Floating => "floating_keybindings",
        }
    }

    /// Two scopes conflict if both can be active at the same time.
    /// `Tiling` and `Floating` are mutually exclusive, so they may reuse
    /// the same chord (e.g. `Mod+Left`).
    pub fn conflicts(self, other: Scope) -> bool {
        self == other || self == Scope::Shared || other == Scope::Shared
    }
}

/// The five groups the Keyboard page shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Tiling,
    Floating,
    Windows,
    Workspaces,
    System,
}

impl Group {
    pub const ALL: [Group; 5] =
        [Group::Tiling, Group::Floating, Group::Windows, Group::Workspaces, Group::System];

    pub fn title(self) -> String {
        match self {
            Group::Tiling => fl!("tiling-mode"),
            Group::Floating => fl!("floating-mode"),
            Group::Windows => fl!("window-management"),
            Group::Workspaces => fl!("workspaces"),
            Group::System => fl!("system-launcher"),
        }
    }

    pub fn description(self) -> String {
        match self {
            Group::Tiling => fl!("tiling-mode-description"),
            Group::Floating => fl!("floating-mode-description"),
            Group::Windows => fl!("window-management-description"),
            Group::Workspaces => fl!("workspace-shortcuts-description"),
            Group::System => fl!("system-launcher-description"),
        }
    }

    pub fn scope(self) -> Scope {
        match self {
            Group::Tiling => Scope::Tiling,
            Group::Floating => Scope::Floating,
            Group::Windows | Group::Workspaces | Group::System => Scope::Shared,
        }
    }
}

pub struct ActionSpec {
    pub name: &'static str,
    pub label: fn() -> String,
    pub param: Param,
    pub group: Group,
}

/// The WM's action list (`keyboard.rs::Action::parse`), with plain labels.
pub const ACTIONS: &[ActionSpec] = &[
    // Tiling mode
    ActionSpec {
        name: "focus_left",
        label: || fl!("focus-left"),
        param: Param::None,
        group: Group::Tiling,
    },
    ActionSpec {
        name: "focus_right",
        label: || fl!("focus-right"),
        param: Param::None,
        group: Group::Tiling,
    },
    ActionSpec {
        name: "focus_up",
        label: || fl!("focus-up"),
        param: Param::None,
        group: Group::Tiling,
    },
    ActionSpec {
        name: "focus_down",
        label: || fl!("focus-down"),
        param: Param::None,
        group: Group::Tiling,
    },
    ActionSpec {
        name: "swap_left",
        label: || fl!("swap-left"),
        param: Param::None,
        group: Group::Tiling,
    },
    ActionSpec {
        name: "swap_right",
        label: || fl!("swap-right"),
        param: Param::None,
        group: Group::Tiling,
    },
    ActionSpec {
        name: "swap_up",
        label: || fl!("swap-up"),
        param: Param::None,
        group: Group::Tiling,
    },
    ActionSpec {
        name: "swap_down",
        label: || fl!("swap-down"),
        param: Param::None,
        group: Group::Tiling,
    },
    // Floating mode
    ActionSpec {
        name: "snap_left",
        label: || fl!("snap-left"),
        param: Param::None,
        group: Group::Floating,
    },
    ActionSpec {
        name: "snap_right",
        label: || fl!("snap-right"),
        param: Param::None,
        group: Group::Floating,
    },
    // Window management (shared)
    ActionSpec {
        name: "toggle_float",
        label: || fl!("toggle-tiling"),
        param: Param::None,
        group: Group::Windows,
    },
    ActionSpec {
        name: "close",
        label: || fl!("close-window"),
        param: Param::None,
        group: Group::Windows,
    },
    ActionSpec {
        name: "maximize",
        label: || fl!("maximize"),
        param: Param::None,
        group: Group::Windows,
    },
    ActionSpec {
        name: "fullscreen",
        label: || fl!("full-screen"),
        param: Param::None,
        group: Group::Windows,
    },
    ActionSpec {
        name: "minimize",
        label: || fl!("minimize"),
        param: Param::None,
        group: Group::Windows,
    },
    ActionSpec {
        name: "hide",
        label: || fl!("hide-window"),
        param: Param::None,
        group: Group::Windows,
    },
    ActionSpec {
        name: "restore_last",
        label: || fl!("restore-window"),
        param: Param::None,
        group: Group::Windows,
    },
    ActionSpec {
        name: "resize_mode",
        label: || fl!("resize-mode"),
        param: Param::None,
        group: Group::Windows,
    },
    ActionSpec {
        name: "grab_mode",
        label: || fl!("window-grab"),
        param: Param::None,
        group: Group::Windows,
    },
    // Workspaces (shared)
    ActionSpec {
        name: "focus_next",
        label: || fl!("next-window"),
        param: Param::None,
        group: Group::Workspaces,
    },
    ActionSpec {
        name: "focus_prev",
        label: || fl!("previous-window"),
        param: Param::None,
        group: Group::Workspaces,
    },
    ActionSpec {
        name: "workspace",
        label: || fl!("switch-workspace"),
        param: Param::Workspace,
        group: Group::Workspaces,
    },
    ActionSpec {
        name: "move_to_workspace",
        label: || fl!("move-to-workspace"),
        param: Param::Workspace,
        group: Group::Workspaces,
    },
    // System & launcher (shared)
    ActionSpec {
        name: "launcher",
        label: || fl!("open-launcher"),
        param: Param::None,
        group: Group::System,
    },
    ActionSpec {
        name: "lock",
        label: || fl!("lock-screen"),
        param: Param::None,
        group: Group::System,
    },
    ActionSpec {
        name: "monitor",
        label: || fl!("open-monitor"),
        param: Param::None,
        group: Group::System,
    },
    ActionSpec {
        name: "cycle_layout",
        label: || fl!("next-layout"),
        param: Param::None,
        group: Group::System,
    },
];

/// Maximum workspace number bound by the generic `1–9` workspace rows.
pub const MAX_WORKSPACE_SHORTCUT: u8 = 9;

/// The fixed list of things a shortcut can do, as the page shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Slot {
    pub action: usize,
}

impl Slot {
    pub fn title(&self) -> String {
        (ACTIONS[self.action].label)()
    }

    pub fn group(&self) -> Group {
        ACTIONS[self.action].group
    }

    pub fn scope(&self) -> Scope {
        self.group().scope()
    }

    pub fn is_workspace(&self) -> bool {
        ACTIONS[self.action].param == Param::Workspace
    }
}

/// The slots, in page order.
pub fn slots() -> Vec<Slot> {
    (0..ACTIONS.len()).map(|action| Slot { action }).collect()
}

/// One editable binding.
///
/// For `Param::None` actions, `key` selects the key from [`KEYS`]. For
/// `Param::Workspace` actions, this row represents the whole `1–9` family
/// (`<mods>+1` .. `<mods>+9`) and `key` is ignored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    pub scope: Scope,
    pub mods: [bool; 4],
    /// Index into [`KEYS`] (used for `Param::None`).
    pub key: usize,
    /// Index into [`ACTIONS`].
    pub action: usize,
}

impl Binding {
    pub fn new() -> Self {
        Self {
            scope: ACTIONS[0].group.scope(),
            mods: [true, false, false, false],
            key: 0,
            action: 0,
        }
    }

    pub fn has(&self, m: Modifier) -> bool {
        self.mods[Modifier::ALL.iter().position(|x| *x == m).unwrap()]
    }

    pub fn set(&mut self, m: Modifier, on: bool) {
        self.mods[Modifier::ALL.iter().position(|x| *x == m).unwrap()] = on;
    }

    pub fn is_workspace(&self) -> bool {
        ACTIONS[self.action].param == Param::Workspace
    }

    fn chord_with_key(&self, key_label: &str) -> String {
        let mut parts: Vec<&str> =
            Modifier::ALL.iter().filter(|m| self.has(**m)).map(|m| m.label()).collect();
        parts.push(key_label);
        parts.join("+")
    }

    /// Display chord: `Mod+Shift+Left`, or `Mod+1–9` for workspace families.
    pub fn chord(&self) -> String {
        if self.is_workspace() {
            self.chord_with_key("1–9")
        } else {
            self.chord_with_key(KEYS[self.key])
        }
    }

    /// Every concrete `(chord, action)` pair this row writes to the config.
    pub fn expanded_entries(&self) -> Vec<(String, String)> {
        let spec = &ACTIONS[self.action];
        match spec.param {
            Param::None => vec![(self.chord_with_key(KEYS[self.key]), spec.name.to_string())],
            Param::Workspace => (1..=MAX_WORKSPACE_SHORTCUT)
                .map(|n| (self.chord_with_key(&n.to_string()), format!("{}:{n}", spec.name)))
                .collect(),
        }
    }

    /// Every concrete chord this row claims (used for conflict detection).
    fn expanded_chords(&self) -> Vec<String> {
        if self.is_workspace() {
            (1..=MAX_WORKSPACE_SHORTCUT).map(|n| self.chord_with_key(&n.to_string())).collect()
        } else {
            vec![self.chord_with_key(KEYS[self.key])]
        }
    }

    /// A fresh binding for a slot: `Mod+A` (or `Mod+1–9` for workspace slots)
    /// until the user picks modifiers / key.
    pub fn for_slot(slot: &Slot) -> Self {
        let shift = ACTIONS[slot.action].name == "move_to_workspace";
        Self { scope: slot.scope(), mods: [true, shift, false, false], key: 0, action: slot.action }
    }

    /// Parse a stored `(chord, action)` pair in `scope`. `None` if the WM
    /// would not parse it either, it uses a key the editor does not list, or
    /// it is a workspace binding whose key does not match its workspace digit
    /// `1..=9`.
    pub fn parse_in(scope: Scope, chord: &str, action: &str) -> Option<Self> {
        let mut mods = [false; 4];
        let mut key = None;
        for part in chord.split('+').map(str::trim) {
            match part.to_uppercase().as_str() {
                "MOD" => mods[0] = true,
                "SHIFT" => mods[1] = true,
                "CTRL" | "CONTROL" => mods[2] = true,
                "ALT" => mods[3] = true,
                other => {
                    let k = KEYS.iter().position(|k| k.to_uppercase() == other)?;
                    if key.is_some() {
                        return None;
                    }
                    key = Some(k);
                }
            }
        }
        let key = key?;
        let (name, param) = match action.split_once(':') {
            Some((n, p)) => (n.trim(), p.trim()),
            None => (action.trim(), ""),
        };
        let action = ACTIONS.iter().position(|a| a.name == name)?;
        match ACTIONS[action].param {
            Param::None => {
                if !param.is_empty() {
                    return None;
                }
                Some(Self { scope, mods, key, action })
            }
            Param::Workspace => {
                let n: u8 = param.parse().ok()?;
                if !(1..=MAX_WORKSPACE_SHORTCUT).contains(&n) || KEYS[key] != n.to_string() {
                    return None;
                }
                // Canonicalise `key` to 0 for the collapsed 1–9 row.
                Some(Self { scope, mods, key: 0, action })
            }
        }
    }

    /// Why this binding cannot be applied, if it cannot.
    pub fn problem(&self) -> Option<String> {
        None
    }
}

impl Default for Binding {
    fn default() -> Self {
        Self::new()
    }
}

/// The editor: every binding across the three WM maps.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Bindings {
    pub rows: Vec<Binding>,
    /// Bindings the document held that the editor cannot represent (a key it
    /// does not list, a `launch:` binding, or a non-standard workspace key).
    /// Preserved verbatim on write.
    pub opaque: Vec<(Scope, String, String)>,
}

impl Bindings {
    /// Read `keybindings`, `tiling_keybindings`, and `floating_keybindings`
    /// out of the effective document.
    pub fn from_document(doc: &Value) -> Self {
        let mut out = Self::default();
        for scope in Scope::ALL {
            let Some(Value::Map(map)) = crate::schema::get(doc, scope.config_key()) else {
                continue;
            };
            for (k, v) in map.iter() {
                let (Value::String(chord), Value::String(action)) = (k, v) else { continue };
                match Binding::parse_in(scope, chord, action) {
                    Some(b) if b.is_workspace() => {
                        if let Some(existing) =
                            out.rows.iter().find(|r| r.scope == b.scope && r.action == b.action)
                        {
                            if existing.mods != b.mods {
                                out.opaque.push((scope, chord.clone(), action.clone()));
                            }
                        } else {
                            out.rows.push(b);
                        }
                    }
                    Some(b) => out.rows.push(b),
                    None => out.opaque.push((scope, chord.clone(), action.clone())),
                }
            }
        }
        out
    }

    /// The row bound to `slot`, if any.
    pub fn row_for(&self, slot: &Slot) -> Option<usize> {
        self.rows.iter().position(|b| b.scope == slot.scope() && b.action == slot.action)
    }

    /// Row indices whose chord conflicts with another row that can be active
    /// at the same time (Tiling and Floating do not conflict with each other).
    pub fn duplicates(&self) -> Vec<usize> {
        let expanded: Vec<Vec<String>> = self.rows.iter().map(Binding::expanded_chords).collect();
        (0..expanded.len())
            .filter(|&i| {
                expanded.iter().enumerate().any(|(j, cs)| {
                    j != i
                        && self.rows[i].scope.conflicts(self.rows[j].scope)
                        && expanded[i].iter().any(|c| cs.contains(c))
                })
            })
            .collect()
    }

    /// The first reason the whole set cannot be applied.
    pub fn problem(&self) -> Option<String> {
        if !self.duplicates().is_empty() {
            return Some(fl!("shortcuts-share-keys"));
        }
        self.rows.iter().find_map(Binding::problem)
    }

    /// The fragment that replaces all three binding maps atomically.
    pub fn to_fragment(&self) -> String {
        let mut sections = Vec::with_capacity(Scope::ALL.len());
        for scope in Scope::ALL {
            let mut entries: BTreeMap<String, String> = BTreeMap::new();
            for b in self.rows.iter().filter(|b| b.scope == scope) {
                for (c, a) in b.expanded_entries() {
                    entries.insert(c, a);
                }
            }
            for (s, c, a) in &self.opaque {
                if *s == scope {
                    entries.entry(c.clone()).or_insert_with(|| a.clone());
                }
            }
            let body: Vec<String> = entries.iter().map(|(c, a)| format!("{c:?}: {a:?}")).collect();
            sections.push(format!("{}: {{{}}}", scope.config_key(), body.join(", ")));
        }
        format!("({})", sections.join(", "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEFAULTS: &str = include_str!("../../camellia_settings/data/defaults.ron");

    /// Every chord across all three packaged maps round-trips through the
    /// editor cleanly, with zero conflicts (even though `Mod+Left`/`Mod+Right`
    /// appear in both tiling and floating maps), and the `1–9` workspace
    /// families collapse to two rows and expand back to all 18 entries.
    #[test]
    fn the_packaged_bindings_round_trip() {
        let doc: Value = ron::from_str(DEFAULTS).unwrap();
        let b = Bindings::from_document(&doc);
        assert!(b.opaque.is_empty(), "every packaged binding is editable: {:?}", b.opaque);
        assert!(b.rows.len() >= 24);
        assert!(b.problem().is_none(), "packaged defaults conflict: {:?}", b.problem());
        let frag: Value = ron::from_str(&b.to_fragment()).unwrap();
        assert_eq!(Bindings::from_document(&frag), b);
        let Some(Value::Map(shared)) = crate::schema::get(&frag, "keybindings") else {
            panic!("missing keybindings");
        };
        for n in 1..=9 {
            assert_eq!(
                shared.get(&Value::String(format!("Mod+{n}"))),
                Some(&Value::String(format!("workspace:{n}")))
            );
            assert_eq!(
                shared.get(&Value::String(format!("Mod+Shift+{n}"))),
                Some(&Value::String(format!("move_to_workspace:{n}")))
            );
        }
    }

    #[test]
    fn tiling_and_floating_may_reuse_chords_but_same_scope_conflicts() {
        let mut b = Bindings::default();
        b.rows.push(Binding::parse_in(Scope::Tiling, "Mod+Left", "focus_left").unwrap());
        b.rows.push(Binding::parse_in(Scope::Floating, "Mod+Left", "snap_left").unwrap());
        assert!(b.duplicates().is_empty(), "tiling and floating are mutually exclusive");

        b.rows.push(Binding::parse_in(Scope::Shared, "Mod+Left", "close").unwrap());
        assert_eq!(b.duplicates(), vec![0, 1, 2], "shared conflicts with both modes");
    }

    #[test]
    fn workspace_family_conflicts_with_matching_digit_chord() {
        let mut b = Bindings::default();
        b.rows.push(Binding::parse_in(Scope::Shared, "Mod+1", "workspace:1").unwrap());
        b.rows.push(Binding::parse_in(Scope::Shared, "Mod+3", "close").unwrap());
        assert_eq!(b.duplicates(), vec![0, 1]);
    }

    #[test]
    fn slots_cover_the_actions_with_generic_workspace_rows() {
        let s = slots();
        assert_eq!(s.len(), ACTIONS.len());
        assert_eq!(s.iter().filter(|x| x.title() == "Switch to workspace 1–9").count(), 1);
        assert_eq!(s.iter().filter(|x| x.title() == "Move window to workspace 1–9").count(), 1);
        assert!(ACTIONS.iter().all(|a| a.name != "restore_or_minimize"));
        let doc: Value = ron::from_str(DEFAULTS).unwrap();
        let b = Bindings::from_document(&doc);
        for slot in s.iter().filter(|x| x.group() == Group::Workspaces) {
            assert!(b.row_for(slot).is_some(), "{} is unbound in the packaged map", slot.title());
        }
        for slot in s.iter().filter(|x| x.group() == Group::Tiling || x.group() == Group::Floating)
        {
            assert!(b.row_for(slot).is_some(), "{} is unbound in the packaged map", slot.title());
        }
    }

    #[test]
    fn an_unrepresentable_binding_is_kept_verbatim() {
        let doc: Value =
            ron::from_str("(keybindings: {\"Mod+F1\": \"close\", \"Mod+Q\": \"close\"})").unwrap();
        let b = Bindings::from_document(&doc);
        assert_eq!(b.rows.len(), 1);
        assert_eq!(b.opaque, vec![(Scope::Shared, "Mod+F1".to_string(), "close".to_string())]);
        assert!(b.to_fragment().contains("\"Mod+F1\": \"close\""));
    }
}
