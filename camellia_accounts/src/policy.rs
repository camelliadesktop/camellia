// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! The passphrase and display-name rules (u1_accounts_design.md §5).
//! Checked by the daemon wherever a passphrase is set, never only by a UI.

use crate::secret::Secret;
use std::sync::LazyLock;
use unicode_normalization::UnicodeNormalization;

pub const MIN_CHARS: usize = 12;
pub const MAX_BYTES: usize = 1024;
pub const MAX_NAME_BYTES: usize = 128;

/// Common and breached passphrases of at least `MIN_CHARS` characters,
/// lower-case, sorted by code point (`data/BLOCKLIST_SOURCE.txt`).
static BLOCKLIST: LazyLock<Vec<&'static str>> =
    LazyLock::new(|| include_str!("../data/blocklist.txt").lines().collect());

/// Keyboard rows and runs that make a "pattern" passphrase.
const SEQUENCES: &[&str] = &[
    "abcdefghijklmnopqrstuvwxyz",
    "0123456789",
    "qwertyuiopasdfghjklzxcvbnm",
    "qwertyuiop",
    "asdfghjkl",
    "zxcvbnm",
    "1qaz2wsx3edc4rfv5tgb6yhn7ujm8ik9ol0p",
];

/// The longest unit whose repetition counts as a pattern (`abab...`,
/// `passpass...`).
const MAX_REPEATED_UNIT: usize = 4;

#[derive(Debug, PartialEq, Eq)]
pub enum Problem {
    /// Shorter than `MIN_CHARS`.
    TooShort,
    /// Not UTF-8, or longer than `MAX_BYTES`.
    Invalid,
    /// Blocklisted, a pattern, or containing the display name.
    Guessable,
}

/// The passphrase as the KDF sees it: valid UTF-8, NFC.
pub fn normalize(passphrase: &[u8]) -> Result<Secret<String>, Problem> {
    if passphrase.len() > MAX_BYTES {
        return Err(Problem::Invalid);
    }
    let text = std::str::from_utf8(passphrase).map_err(|_| Problem::Invalid)?;
    let nfc = Secret::new(text.nfc().collect::<String>());
    if nfc.len() > MAX_BYTES {
        return Err(Problem::Invalid);
    }
    Ok(nfc)
}

/// A display name as stored: NFC, 1 to `MAX_NAME_BYTES` bytes, no control
/// characters, no leading or trailing space.
pub fn display_name(name: &str) -> Option<String> {
    let nfc: String = name.nfc().collect();
    let valid = !nfc.is_empty()
        && nfc.len() <= MAX_NAME_BYTES
        && nfc.trim() == nfc
        && !nfc.chars().any(char::is_control);
    valid.then_some(nfc)
}

/// The rules for a new passphrase (already `normalize`d) for an account
/// called `display_name`.
pub fn check(display_name: &str, passphrase: &str) -> Result<(), Problem> {
    if passphrase.chars().count() < MIN_CHARS {
        return Err(Problem::TooShort);
    }
    let lower = Secret::new(passphrase.to_lowercase());
    if BLOCKLIST.binary_search(&lower.as_str()).is_ok()
        || is_pattern(&lower)
        || contains_name(&lower, display_name)
    {
        return Err(Problem::Guessable);
    }
    Ok(())
}

/// One short unit repeated, or a run along a keyboard row or the alphabet
/// (either direction, wrapping).
fn is_pattern(lower: &str) -> bool {
    let chars = Secret::new(lower.chars().collect::<Vec<char>>());
    let repeated = (1..=MAX_REPEATED_UNIT).any(|unit| {
        chars.len() >= 2 * unit && chars.iter().enumerate().all(|(i, c)| *c == chars[i % unit])
    });
    if repeated {
        return true;
    }
    let reversed = Secret::new(lower.chars().rev().collect::<String>());
    SEQUENCES.iter().any(|seq| {
        let around = seq.repeat(1 + lower.len() / seq.len() + 1);
        around.contains(lower) || around.contains(reversed.as_str())
    })
}

/// The display name, or any word of it, of 3 or more characters.
fn contains_name(lower: &str, display_name: &str) -> bool {
    let name = display_name.to_lowercase();
    std::iter::once(name.as_str())
        .chain(name.split_whitespace())
        .filter(|part| part.chars().count() >= 3)
        .any(|part| lower.contains(part))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check_bytes(name: &str, passphrase: &[u8]) -> Result<(), Problem> {
        check(name, &normalize(passphrase)?)
    }

    #[test]
    fn good_passphrases_pass() {
        for ok in [
            "correct horse battery staple",
            "Tr0ub4dor&3 is old",
            "ηλιοβασίλεμα στη θάλασσα",
            "twelve chars",
        ] {
            assert_eq!(check_bytes("Pavlos", ok.as_bytes()), Ok(()), "{ok:?}");
        }
    }

    #[test]
    fn length_is_counted_in_characters_after_nfc() {
        assert_eq!(check_bytes("x", b"eleven char"), Err(Problem::TooShort));
        // Twelve characters, each written as e + combining acute: NFC makes
        // them twelve, not twenty-four.
        let decomposed = "e\u{301}".repeat(6) + "abcdeh";
        assert_eq!(normalize(decomposed.as_bytes()).unwrap().chars().count(), 12);
        assert_eq!(check_bytes("x", "ε".repeat(11).as_bytes()), Err(Problem::TooShort));
    }

    #[test]
    fn invalid_input_is_refused() {
        assert_eq!(normalize(&[0xff, 0xfe, 0x41]).err(), Some(Problem::Invalid));
        assert_eq!(normalize(&vec![b'a'; MAX_BYTES + 1]).err(), Some(Problem::Invalid));
        assert!(normalize(&vec![b'a'; MAX_BYTES]).is_ok());
    }

    #[test]
    fn the_blocklist_is_sorted_and_used() {
        assert!(BLOCKLIST.windows(2).all(|w| w[0] < w[1]), "data/blocklist.txt must be sorted");
        assert!(BLOCKLIST.len() > 10_000);
        assert!(BLOCKLIST.iter().all(|w| w.chars().count() >= MIN_CHARS));
        assert_eq!(check_bytes("x", b"wrestlemania"), Err(Problem::Guessable));
        assert_eq!(check_bytes("x", b"WrestleMania"), Err(Problem::Guessable), "case-insensitive");
        assert_eq!(check_bytes("x", b"lovelovelove"), Err(Problem::Guessable));
    }

    #[test]
    fn patterns_are_guessable() {
        for bad in [
            "aaaaaaaaaaaa",
            "abababababab",
            "passpasspass",
            "abcdefghijkl",
            "lkjihgfedcba",
            "123456789012",
            "qwertyuiopas",
            "1qaz2wsx3edc",
            "7890123456789",
        ] {
            assert_eq!(check_bytes("x", bad.as_bytes()), Err(Problem::Guessable), "{bad:?}");
        }
    }

    #[test]
    fn the_display_name_may_not_be_in_it() {
        assert_eq!(check_bytes("Pavlos", b"pavlos is great 2026"), Err(Problem::Guessable));
        assert_eq!(
            check_bytes("Anna Papadopoulou", b"my name is ANNA really"),
            Err(Problem::Guessable)
        );
        // A word shorter than three characters does not count.
        assert_eq!(check_bytes("Al", b"albatross flying low"), Ok(()));
    }

    #[test]
    fn display_names() {
        assert_eq!(display_name("Pavlos").as_deref(), Some("Pavlos"));
        assert_eq!(display_name("Ζωή").as_deref(), Some("Ζωή"));
        for bad in ["", " lead", "trail ", "tab\there", &"x".repeat(MAX_NAME_BYTES + 1)] {
            assert_eq!(display_name(bad), None, "{bad:?}");
        }
    }
}
