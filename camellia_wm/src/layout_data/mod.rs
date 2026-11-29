// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! A12 -- the keyboard layout tables.
//!
//! `generated.rs` is written by `third_party_patches/gen_camellia_layouts.py`
//! from xkeyboard-config as libxkbcommon resolves it on the host, and is never
//! edited by hand. This module holds the types it is written against and the
//! lookup, and pins the generator with a golden test: a representative set of
//! `(layout, key, modifiers) -> output` per family, so an xkb, generator or
//! mapping drift diffs here rather than on a user's screen.
//!
//! The translation logic is `crate::render::keyboard_layout`, which is what
//! the interposer calls.

#![allow(dead_code)]

#[rustfmt::skip]
#[rustfmt::skip] // Generated: its generator owns the format (STYLE.md).
mod generated;

pub use generated::{COMPOSE, COMPOSE_DEAD, DEAD_ALONE, DeadKey, LAYOUTS};

/// What a key produces at one modifier state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Output {
    /// The layout says nothing at this level: the platform's meaning stands.
    None,
    /// A character, delivered as `KeyMeaning::Codepoint`.
    Char(char),
    /// A dead key: consumed, composed with the next character.
    Dead(DeadKey),
}

/// One layout: its xkb name (`"gr"`), its indicator label (`"EL"`), and the
/// keys it defines, sorted by HID usage. Each key carries the eight outputs
/// indexed by [`slot`]. Equality is by name: there is one static table per
/// name, and comparing 512 outputs to decide that is pointless.
pub struct Layout {
    pub name: &'static str,
    pub label: &'static str,
    pub keys: &'static [(u16, [Output; 8])],
}

/// The modifier state a lookup is keyed on -- the three that select an xkb
/// level. `Ctrl`/`Meta` are deliberately not here (design §3.4).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub shift: bool,
    pub altgr: bool,
    pub caps: bool,
}

/// The index into a key's eight outputs: `shift | altgr << 1 | caps << 2`,
/// the order the generator iterates.
pub fn slot(m: Mods) -> usize {
    (m.shift as usize) | ((m.altgr as usize) << 1) | ((m.caps as usize) << 2)
}

impl PartialEq for Layout {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
    }
}
impl Eq for Layout {}

impl std::fmt::Debug for Layout {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Layout({} / {}, {} keys)", self.name, self.label, self.keys.len())
    }
}

impl Layout {
    /// The output for `usage` at `mods`; `None` for a key the layout does
    /// not define (forward the platform's meaning).
    pub fn lookup(&self, usage: u16, mods: Mods) -> Output {
        match self.keys.binary_search_by_key(&usage, |(u, _)| *u) {
            Ok(i) => self.keys[i].1[slot(mods)],
            Err(_) => Output::None,
        }
    }
}

/// Find a shipped layout by xkb name.
pub fn find(name: &str) -> Option<&'static Layout> {
    LAYOUTS.iter().find(|l| l.name == name)
}

/// Dead key + base character, if the pair composes.
pub fn compose(dead: DeadKey, base: char) -> Option<char> {
    COMPOSE.iter().find(|(d, b, _)| *d == dead && *b == base).map(|(_, _, c)| *c)
}

/// Dead key + dead key, if the pair composes (`´´` -> `´`).
pub fn compose_dead(first: DeadKey, second: DeadKey) -> Option<char> {
    COMPOSE_DEAD.iter().find(|(a, b, _)| *a == first && *b == second).map(|(_, _, c)| *c)
}

/// A dead key's standalone form (`´` for acute), if it has one. Absent for a
/// key xkb cancels silently (Greek psili at level 3).
pub fn dead_alone(dead: DeadKey) -> Option<char> {
    DEAD_ALONE.iter().find(|(d, _)| *d == dead).map(|(_, c)| *c)
}

#[cfg(test)]
mod tests {
    use super::*;

    // HID usages used below.
    const A: u16 = 0x04;
    const E: u16 = 0x08;
    const I: u16 = 0x0c;
    const Q: u16 = 0x14;
    const W: u16 = 0x1a;
    const Y: u16 = 0x1c;
    const Z: u16 = 0x1d;
    const N1: u16 = 0x1e;
    const N2: u16 = 0x1f;
    const N8: u16 = 0x25;
    const N0: u16 = 0x27;
    const LBRACKET: u16 = 0x2f;
    const SEMICOLON: u16 = 0x33;
    const SPACE: u16 = 0x2c;
    const ISO: u16 = 0x64;
    const F1: u16 = 0x3a;

    fn m(shift: bool, altgr: bool, caps: bool) -> Mods {
        Mods { shift, altgr, caps }
    }
    fn plain() -> Mods {
        m(false, false, false)
    }
    fn shift() -> Mods {
        m(true, false, false)
    }
    fn altgr() -> Mods {
        m(false, true, false)
    }
    fn caps() -> Mods {
        m(false, false, true)
    }

    #[test]
    fn every_layout_is_sorted_by_usage_and_named() {
        assert_eq!(LAYOUTS.len(), 25);
        for l in LAYOUTS {
            assert!(!l.name.is_empty() && !l.label.is_empty());
            assert!(l.keys.windows(2).all(|w| w[0].0 < w[1].0), "{} unsorted", l.name);
            assert!(l.keys.iter().all(|(_, o)| o.iter().any(|x| *x != Output::None)));
        }
        let mut names: Vec<&str> = LAYOUTS.iter().map(|l| l.name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), LAYOUTS.len(), "a layout name repeats");
    }

    /// The generator golden. Every value here is what xkbcommon answered on
    /// the host; a change is a data change and must be reviewed as one.
    #[test]
    fn us_is_the_identity_on_ascii() {
        let us = find("us").unwrap();
        assert_eq!(us.lookup(A, plain()), Output::Char('a'));
        assert_eq!(us.lookup(A, shift()), Output::Char('A'));
        assert_eq!(us.lookup(A, caps()), Output::Char('A'));
        assert_eq!(us.lookup(A, m(true, false, true)), Output::Char('a'));
        assert_eq!(us.lookup(N1, plain()), Output::Char('1'));
        assert_eq!(us.lookup(N1, shift()), Output::Char('!'));
        assert_eq!(us.lookup(N1, caps()), Output::Char('1'), "Caps is alphabetic only");
        assert_eq!(us.lookup(SEMICOLON, plain()), Output::Char(';'));
        assert_eq!(us.lookup(SPACE, plain()), Output::Char(' '));
        assert_eq!(us.lookup(F1, plain()), Output::None, "function keys are not in the table");
    }

    #[test]
    fn greek() {
        let gr = find("gr").unwrap();
        assert_eq!(gr.label, "EL");
        assert_eq!(gr.lookup(A, plain()), Output::Char('α'));
        assert_eq!(gr.lookup(A, shift()), Output::Char('Α'));
        assert_eq!(gr.lookup(A, caps()), Output::Char('Α'));
        assert_eq!(gr.lookup(A, m(true, false, true)), Output::Char('α'));
        // Final sigma on W; `Shift+W` is the dialytika-tonos dead key, the
        // Windows Greek convention (a generator override: xkb has a second
        // capital sigma there and no single-key way to type ΐ).
        assert_eq!(gr.lookup(W, plain()), Output::Char('ς'));
        assert_eq!(gr.lookup(W, shift()), Output::Dead(DeadKey::DialytikaTonos));
        assert_eq!(gr.lookup(0x16, shift()), Output::Char('Σ'), "Shift+S is still sigma");
        // Tonos and dialytika are dead keys on the semicolon.
        assert_eq!(gr.lookup(SEMICOLON, plain()), Output::Dead(DeadKey::Acute));
        assert_eq!(gr.lookup(SEMICOLON, shift()), Output::Dead(DeadKey::Diaeresis));
        // Q is the one Latin-only key: `;` and `:`.
        assert_eq!(gr.lookup(Q, plain()), Output::Char(';'));
        assert_eq!(gr.lookup(Q, shift()), Output::Char(':'));
        assert_eq!(gr.lookup(ISO, plain()), Output::Char('«'));
        assert_eq!(gr.lookup(N2, shift()), Output::Char('@'));
    }

    #[test]
    fn german() {
        let de = find("de").unwrap();
        assert_eq!(de.lookup(Y, plain()), Output::Char('z'));
        assert_eq!(de.lookup(Z, plain()), Output::Char('y'));
        assert_eq!(de.lookup(Q, altgr()), Output::Char('@'));
        assert_eq!(de.lookup(N8, altgr()), Output::Char('['));
        assert_eq!(de.lookup(LBRACKET, plain()), Output::Char('ü'));
        assert_eq!(de.lookup(LBRACKET, caps()), Output::Char('Ü'));
        assert_eq!(de.lookup(ISO, plain()), Output::Char('<'));
        assert_eq!(de.lookup(ISO, shift()), Output::Char('>'));
        assert_eq!(de.lookup(N2, shift()), Output::Char('"'));
    }

    #[test]
    fn french() {
        let fr = find("fr").unwrap();
        assert_eq!(fr.lookup(A, plain()), Output::Char('q'), "AZERTY");
        assert_eq!(fr.lookup(Q, plain()), Output::Char('a'));
        assert_eq!(fr.lookup(N2, plain()), Output::Char('é'));
        assert_eq!(fr.lookup(N2, shift()), Output::Char('2'));
        assert_eq!(fr.lookup(N2, caps()), Output::Char('É'), "Caps reaches accented letters");
        assert_eq!(fr.lookup(N0, altgr()), Output::Char('@'));
        assert_eq!(fr.lookup(LBRACKET, plain()), Output::Dead(DeadKey::Circumflex));
        assert_eq!(fr.lookup(LBRACKET, shift()), Output::Dead(DeadKey::Diaeresis));
    }

    #[test]
    fn compose_pairs_from_xkbs_own_table() {
        assert_eq!(compose(DeadKey::Acute, 'e'), Some('é'));
        assert_eq!(compose(DeadKey::Acute, 'α'), Some('ά'), "Greek tonos");
        assert_eq!(compose(DeadKey::Diaeresis, 'ι'), Some('ϊ'));
        assert_eq!(compose(DeadKey::DialytikaTonos, 'ι'), Some('ΐ'));
        assert_eq!(compose(DeadKey::DialytikaTonos, 'υ'), Some('ΰ'));
        assert_eq!(dead_alone(DeadKey::DialytikaTonos), Some('΅'));
        assert_eq!(compose(DeadKey::Circumflex, 'a'), Some('â'));
        assert_eq!(compose(DeadKey::Tilde, 'n'), Some('ñ'));
        assert_eq!(compose(DeadKey::Caron, 'c'), Some('č'));
        assert_eq!(compose(DeadKey::Acute, 'x'), None, "nothing to compose");
        // xkb's Compose gives the ASCII apostrophe for acute + space (and the
        // real accent only for acute + acute, below).
        assert_eq!(dead_alone(DeadKey::Acute), Some('\''));
        assert_eq!(dead_alone(DeadKey::Circumflex), Some('^'));
        assert_eq!(compose_dead(DeadKey::Acute, DeadKey::Acute), Some('´'));
        assert_eq!(compose_dead(DeadKey::Acute, DeadKey::Diaeresis), None);
        // A dead key xkb cancels silently on its own.
        assert_eq!(dead_alone(DeadKey::AboveComma), None);
    }

    #[test]
    fn slot_order_matches_the_generator() {
        assert_eq!(slot(plain()), 0);
        assert_eq!(slot(shift()), 1);
        assert_eq!(slot(altgr()), 2);
        assert_eq!(slot(caps()), 4);
        assert_eq!(slot(m(true, true, true)), 7);
    }

    #[test]
    fn unknown_names_and_usages() {
        assert!(find("xx").is_none());
        assert_eq!(find("us").unwrap().lookup(0x0000, plain()), Output::None);
        // Neither E nor I define AltGr on `us`, which is what `None` is for.
        assert_eq!(find("us").unwrap().lookup(E, altgr()), Output::Char('e'));
        assert_eq!(find("us").unwrap().lookup(I, altgr()), Output::Char('i'));
    }
}
