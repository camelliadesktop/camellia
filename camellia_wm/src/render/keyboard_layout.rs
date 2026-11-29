// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! A12 -- keyboard layout translation and the dead-key state machine, plus
//! the layout selection state. Pure: no FIDL, no I/O; the interposer
//! (`keyboard.rs`) maps its `KeyEvent` onto [`KeyPress`] and applies the
//! [`Translation`] it gets back.
//!
//! The rules (design §3.2-3.4):
//!
//! 1. Releases forward untouched, except the release of a key whose press was
//!    consumed (a dead key), which is consumed too.
//! 2. A press with `Ctrl` or `Meta` held is **not translated**: `Ctrl+C`
//!    copies in every layout (§3.4). It also clears a pending dead key.
//! 3. Otherwise the layout table decides: a character is delivered (composed
//!    with a pending dead key if there is one), a dead key is consumed and
//!    remembered, an undefined key forwards untouched.
//! 4. A pending dead key followed by something it cannot compose with emits
//!    the dead key's standalone form *and then* the character -- Linux's
//!    behaviour, nothing swallowed. Two dead keys compose if xkb says they do
//!    (`´´` -> `´`); otherwise the first's standalone form is emitted and the
//!    second stays pending.
//! 5. `Escape` while pending consumes the press and clears; a focus change or
//!    a layout switch clears without emitting.
//!
//! Design: [documentation/a12_keyboard_layouts.md](../../../documentation/a12_keyboard_layouts.md).

use crate::layout_data::{self, DeadKey, Layout, Mods, Output};
use serde::{Deserialize, Serialize};

/// HID usage of Escape, the one non-printable key the compose machine reacts to.
const ESCAPE: u16 = 0x29;

/// One key event, as the translator sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyPress {
    /// HID usage (page 7).
    pub usage: u16,
    pub pressed: bool,
    pub mods: Mods,
    /// `Ctrl` or `Meta` held: the press is a shortcut, not text.
    pub shortcut: bool,
}

/// What the interposer does with the event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Translation {
    /// Forward the event untouched.
    Passthrough,
    /// Forward the event with `key_meaning` rewritten to this character.
    Rewrite(char),
    /// Forward a synthesised press+release carrying `first`, then this event
    /// rewritten to `then`: a dead key that did not compose.
    Two { first: char, then: char },
    /// Answer `Handled`, forward nothing.
    Consume,
}

/// The dead-key state: at most one pending key, plus the usage whose press
/// was consumed so its release can be consumed too.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Compose {
    pending: Option<DeadKey>,
    consumed_usage: Option<u16>,
}

impl Compose {
    pub fn pending(&self) -> Option<DeadKey> {
        self.pending
    }

    /// Forget a pending dead key without emitting anything: focus change,
    /// layout switch, shortcut.
    pub fn clear(&mut self) {
        self.pending = None;
    }

    fn take_pending(&mut self) -> Option<DeadKey> {
        self.pending.take()
    }
}

/// Translate one event against `layout`.
pub fn translate(layout: &Layout, compose: &mut Compose, ev: KeyPress) -> Translation {
    if !ev.pressed {
        // Rule 1: a consumed press's release is consumed; every other
        // release is the platform's business.
        if compose.consumed_usage == Some(ev.usage) {
            compose.consumed_usage = None;
            return Translation::Consume;
        }
        return Translation::Passthrough;
    }
    if ev.shortcut {
        // Rule 2.
        compose.clear();
        return Translation::Passthrough;
    }
    if ev.usage == ESCAPE {
        // Rule 5: Escape cancels a pending dead key and is spent doing so.
        if compose.take_pending().is_some() {
            compose.consumed_usage = Some(ev.usage);
            return Translation::Consume;
        }
        return Translation::Passthrough;
    }
    match layout.lookup(ev.usage, ev.mods) {
        Output::None => Translation::Passthrough,
        Output::Char(c) => match compose.take_pending() {
            None => Translation::Rewrite(c),
            Some(d) => match layout_data::compose(d, c) {
                Some(composed) => Translation::Rewrite(composed),
                None => match layout_data::dead_alone(d) {
                    // Rule 4: nothing swallowed.
                    Some(alone) => Translation::Two { first: alone, then: c },
                    // A dead key xkb cancels silently: just the character.
                    None => Translation::Rewrite(c),
                },
            },
        },
        Output::Dead(d) => {
            compose.consumed_usage = Some(ev.usage);
            match compose.take_pending() {
                None => {
                    compose.pending = Some(d);
                    Translation::Consume
                }
                Some(first) => match layout_data::compose_dead(first, d) {
                    Some(c) => Translation::Rewrite(c),
                    None => {
                        compose.pending = Some(d);
                        match layout_data::dead_alone(first) {
                            Some(alone) => Translation::Rewrite(alone),
                            None => Translation::Consume,
                        }
                    }
                },
            }
        }
    }
}

// --- selection state ---------------------------------------------------------

/// The persisted choice: what the user last switched to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Persisted {
    pub active: String,
}

/// The desktop's layout selection: the configured cycle order and the active
/// one. One value for the whole desktop (design §1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selection {
    order: Vec<&'static Layout>,
    active: usize,
    generation: u64,
}

impl Selection {
    /// Build from the configured `input.layouts` (unknown names dropped and
    /// returned for the caller to warn about; empty falls back to `us`) and
    /// the persisted choice (honoured only if it is in the order).
    pub fn new(configured: &[String], persisted: Option<&str>) -> (Self, Vec<String>) {
        let mut unknown = Vec::new();
        let mut order: Vec<&'static Layout> = Vec::new();
        for name in configured {
            match layout_data::find(name) {
                Some(l) if !order.iter().any(|o| o.name == l.name) => order.push(l),
                Some(_) => {}
                None => unknown.push(name.clone()),
            }
        }
        if order.is_empty() {
            order.push(layout_data::find("us").expect("us is shipped"));
        }
        let active = persisted.and_then(|p| order.iter().position(|l| l.name == p)).unwrap_or(0);
        (Self { order, active, generation: 1 }, unknown)
    }

    pub fn active(&self) -> &'static Layout {
        self.order[self.active]
    }

    pub fn order(&self) -> impl Iterator<Item = &'static Layout> + '_ {
        self.order.iter().copied()
    }

    /// Bumped on every change, for the hanging get.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Step to the next layout in the order. Returns whether anything changed.
    pub fn cycle(&mut self) -> bool {
        if self.order.len() < 2 {
            return false;
        }
        self.active = (self.active + 1) % self.order.len();
        self.generation += 1;
        true
    }

    /// Select by name. `Err` for a name not in the order; `Ok(false)` when
    /// it is already active.
    pub fn set(&mut self, name: &str) -> Result<bool, ()> {
        let i = self.order.iter().position(|l| l.name == name).ok_or(())?;
        if i == self.active {
            return Ok(false);
        }
        self.active = i;
        self.generation += 1;
        Ok(true)
    }

    /// A configuration change: rebuild the order, keeping the active layout
    /// if it survives, else the first. Returns whether the active changed.
    pub fn reconfigure(&mut self, configured: &[String]) -> (bool, Vec<String>) {
        let current = self.active().name;
        let (fresh, unknown) = Self::new(configured, Some(current));
        let moved = fresh.active().name != current;
        let changed = moved || fresh.order != self.order;
        self.order = fresh.order;
        self.active = fresh.active;
        if changed {
            self.generation += 1;
        }
        (moved, unknown)
    }

    pub fn persisted(&self) -> Persisted {
        Persisted { active: self.active().name.to_string() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: u16 = 0x04;
    const E: u16 = 0x08;
    const I: u16 = 0x0c;
    const X: u16 = 0x1b;
    const SEMICOLON: u16 = 0x33;
    const LBRACKET: u16 = 0x2f;
    const F1: u16 = 0x3a;

    fn press(usage: u16) -> KeyPress {
        KeyPress { usage, pressed: true, mods: Mods::default(), shortcut: false }
    }
    fn release(usage: u16) -> KeyPress {
        KeyPress { pressed: false, ..press(usage) }
    }
    fn shifted(usage: u16) -> KeyPress {
        KeyPress { mods: Mods { shift: true, ..Mods::default() }, ..press(usage) }
    }
    fn gr() -> &'static Layout {
        layout_data::find("gr").unwrap()
    }
    fn fr() -> &'static Layout {
        layout_data::find("fr").unwrap()
    }

    #[test]
    fn plain_letters_are_rewritten_and_releases_pass() {
        let mut c = Compose::default();
        assert_eq!(translate(gr(), &mut c, press(A)), Translation::Rewrite('α'));
        assert_eq!(translate(gr(), &mut c, release(A)), Translation::Passthrough);
        assert_eq!(translate(gr(), &mut c, shifted(A)), Translation::Rewrite('Α'));
        assert_eq!(translate(gr(), &mut c, press(F1)), Translation::Passthrough);
    }

    #[test]
    fn tonos_composes_with_alpha() {
        let mut c = Compose::default();
        assert_eq!(translate(gr(), &mut c, press(SEMICOLON)), Translation::Consume);
        assert_eq!(c.pending(), Some(DeadKey::Acute));
        // The dead key's release is consumed too: no orphan.
        assert_eq!(translate(gr(), &mut c, release(SEMICOLON)), Translation::Consume);
        assert_eq!(translate(gr(), &mut c, press(A)), Translation::Rewrite('ά'));
        assert_eq!(c.pending(), None);
        // Dialytika on shift.
        assert_eq!(translate(gr(), &mut c, shifted(SEMICOLON)), Translation::Consume);
        assert_eq!(translate(gr(), &mut c, press(I)), Translation::Rewrite('ϊ'));
    }

    #[test]
    fn a_dead_key_that_does_not_compose_emits_both() {
        let mut c = Compose::default();
        assert_eq!(translate(fr(), &mut c, press(LBRACKET)), Translation::Consume);
        assert_eq!(translate(fr(), &mut c, press(X)), Translation::Two { first: '^', then: 'x' });
        // And Greek: tonos then a consonant gives the apostrophe xkb gives.
        translate(gr(), &mut c, press(SEMICOLON));
        assert_eq!(translate(gr(), &mut c, press(X)), Translation::Two { first: '\'', then: 'χ' });
        assert_eq!(c.pending(), None);
        // Circumflex + e composes.
        assert_eq!(translate(fr(), &mut c, press(LBRACKET)), Translation::Consume);
        assert_eq!(translate(fr(), &mut c, press(E)), Translation::Rewrite('ê'));
    }

    #[test]
    fn two_dead_keys() {
        let mut c = Compose::default();
        // acute, acute -> the accent itself, idle after.
        translate(gr(), &mut c, press(SEMICOLON));
        assert_eq!(translate(gr(), &mut c, press(SEMICOLON)), Translation::Rewrite('´'));
        assert_eq!(c.pending(), None);
        // acute then diaeresis: no pair, so the acute stands alone and the
        // diaeresis is pending.
        translate(gr(), &mut c, press(SEMICOLON));
        assert_eq!(translate(gr(), &mut c, shifted(SEMICOLON)), Translation::Rewrite('\''));
        assert_eq!(c.pending(), Some(DeadKey::Diaeresis));
    }

    #[test]
    fn escape_clears_and_is_spent_only_when_pending() {
        let mut c = Compose::default();
        assert_eq!(translate(gr(), &mut c, press(ESCAPE)), Translation::Passthrough);
        translate(gr(), &mut c, press(SEMICOLON));
        assert_eq!(translate(gr(), &mut c, press(ESCAPE)), Translation::Consume);
        assert_eq!(translate(gr(), &mut c, release(ESCAPE)), Translation::Consume);
        assert_eq!(c.pending(), None);
        assert_eq!(translate(gr(), &mut c, press(A)), Translation::Rewrite('α'));
    }

    #[test]
    fn shortcuts_are_latin_and_clear_a_pending_dead_key() {
        let mut c = Compose::default();
        translate(gr(), &mut c, press(SEMICOLON));
        let ctrl_c = KeyPress { shortcut: true, ..press(0x06) };
        assert_eq!(translate(gr(), &mut c, ctrl_c), Translation::Passthrough);
        assert_eq!(c.pending(), None);
    }

    #[test]
    fn a_focus_change_clears_without_emitting() {
        let mut c = Compose::default();
        translate(gr(), &mut c, press(SEMICOLON));
        c.clear();
        assert_eq!(translate(gr(), &mut c, press(A)), Translation::Rewrite('α'));
    }

    /// Compose never holds more than one key and never consumes two presses
    /// without emitting or resetting: a random walk over a layout's keys.
    #[test]
    fn compose_never_swallows_typing() {
        let layout = fr();
        let mut c = Compose::default();
        let mut seed: u64 = 0x9e3779b97f4a7c15;
        let mut consumed_in_a_row = 0;
        for _ in 0..5000 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let (usage, _) = layout.keys[(seed % layout.keys.len() as u64) as usize];
            let mods = Mods { shift: seed & 1 << 20 != 0, altgr: seed & 1 << 21 != 0, caps: false };
            let t =
                translate(layout, &mut c, KeyPress { usage, pressed: true, mods, shortcut: false });
            consumed_in_a_row = if t == Translation::Consume { consumed_in_a_row + 1 } else { 0 };
            assert!(consumed_in_a_row <= 1, "two consumed presses in a row at {usage:#x}");
            translate(layout, &mut c, KeyPress { usage, pressed: false, mods, shortcut: false });
        }
    }

    // --- selection ---

    fn names(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn selection_filters_dedups_and_falls_back_to_us() {
        let (s, unknown) = Selection::new(&names(&["gr", "xx", "de", "gr"]), None);
        assert_eq!(unknown, vec!["xx".to_string()]);
        assert_eq!(s.order().map(|l| l.name).collect::<Vec<_>>(), vec!["gr", "de"]);
        assert_eq!(s.active().name, "gr");
        let (s, _) = Selection::new(&[], None);
        assert_eq!(s.active().name, "us");
        let (s, _) = Selection::new(&names(&["zz"]), None);
        assert_eq!(s.active().name, "us");
    }

    #[test]
    fn the_persisted_choice_wins_only_if_configured() {
        let (s, _) = Selection::new(&names(&["us", "gr"]), Some("gr"));
        assert_eq!(s.active().name, "gr");
        let (s, _) = Selection::new(&names(&["us", "gr"]), Some("de"));
        assert_eq!(s.active().name, "us");
        assert_eq!(s.persisted(), Persisted { active: "us".into() });
    }

    #[test]
    fn cycle_wraps_and_set_selects() {
        let (mut s, _) = Selection::new(&names(&["us", "fr", "gr"]), None);
        let g = s.generation();
        assert!(s.cycle());
        assert_eq!(s.active().name, "fr");
        assert!(s.cycle());
        assert!(s.cycle());
        assert_eq!(s.active().name, "us");
        assert_eq!(s.generation(), g + 3);
        assert_eq!(s.set("gr"), Ok(true));
        assert_eq!(s.set("gr"), Ok(false));
        assert_eq!(s.set("de"), Err(()));
        assert_eq!(s.active().name, "gr");
        let (mut one, _) = Selection::new(&names(&["us"]), None);
        assert!(!one.cycle(), "one layout has nothing to cycle to");
    }

    #[test]
    fn reconfigure_keeps_the_active_layout_when_it_survives() {
        let (mut s, _) = Selection::new(&names(&["us", "gr"]), Some("gr"));
        let (moved, _) = s.reconfigure(&names(&["de", "gr", "us"]));
        assert!(!moved);
        assert_eq!(s.active().name, "gr");
        assert_eq!(s.order().map(|l| l.name).collect::<Vec<_>>(), vec!["de", "gr", "us"]);
        let (moved, _) = s.reconfigure(&names(&["de", "us"]));
        assert!(moved);
        assert_eq!(s.active().name, "de");
    }

    #[test]
    fn persisted_round_trips_as_ron() {
        let p = Persisted { active: "gr".into() };
        let text = ron::to_string(&p).unwrap();
        assert_eq!(ron::from_str::<Persisted>(&text).unwrap(), p);
    }
}
