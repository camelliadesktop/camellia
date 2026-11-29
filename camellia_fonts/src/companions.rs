// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! K6a: companion fallback.
//!
//! A type family such as IBM Plex is published as one Latin family plus one
//! family per script it designs for (IBM Plex Sans Arabic, ... JP, SC). When
//! the interface font is a member of such a superfamily, text in another
//! script should fall back to the superfamily's own design for it, not to
//! whatever Noto face cosmic-text's fallback list names.
//!
//! cosmic-text picks a fallback face by **name**: for each script its
//! platform list (`font/fallback/unix.rs`) names the families to try, e.g.
//! Arabic -> "Noto Sans Arabic", Han -> "Noto Sans CJK SC". This module's
//! [`CompanionFallback`] is a [`Fallback`] that puts the interface family's
//! companion in front of the name it would replace, and keeps the original
//! behind it: a code point the companion lacks (Korean Hanja in Plex Sans KR,
//! say) still reaches Noto. Nothing is renamed, so asking for a Noto family
//! by name still gets Noto, and choosing another interface family restores
//! the platform lists exactly.
//!
//! cosmic-text reads a fallback only when its `FontSystem` is built, so
//! applying one means rebuilding the system around the same database: the
//! iced fork's `FontSystem::set_fallback`, or the WM's `ChromeFonts`.

use cosmic_text::{Fallback, PlatformFallback};
use std::collections::HashMap;

/// Per interface family, its companions: (the name cosmic-text's platform
/// list asks for, the companion family to try first). Every companion must
/// be in the font server's collection; its integration test checks.
pub const COMPANIONS: &[(&str, &[(&str, &str)])] = &[(
    "IBM Plex Sans",
    &[
        ("Noto Sans Arabic", "IBM Plex Sans Arabic"),
        ("Noto Sans Hebrew", "IBM Plex Sans Hebrew"),
        ("Noto Sans Devanagari", "IBM Plex Sans Devanagari"),
        ("Noto Sans Thai", "IBM Plex Sans Thai"),
        ("Noto Sans CJK JP", "IBM Plex Sans JP"),
        ("Noto Sans CJK KR", "IBM Plex Sans KR"),
        ("Noto Sans CJK SC", "IBM Plex Sans SC"),
        ("Noto Sans CJK TC", "IBM Plex Sans TC"),
        // Plex has no Hong Kong family; Traditional is the nearer design.
        ("Noto Sans CJK HK", "IBM Plex Sans TC"),
    ],
)];

/// The companions of `family` (case-insensitive), empty when it has none.
/// Two families with the same answer need no rebuild between them.
pub fn companions_of(family: Option<&str>) -> &'static [(&'static str, &'static str)] {
    family
        .and_then(|f| COMPANIONS.iter().find(|(name, _)| name.eq_ignore_ascii_case(f)))
        .map(|(_, list)| *list)
        .unwrap_or(&[])
}

/// cosmic-text's platform fallback with an interface family's companions in
/// front of the names they stand for.
#[derive(Debug)]
pub struct CompanionFallback {
    /// Platform name -> [companion, platform name].
    lists: HashMap<&'static str, [&'static str; 2]>,
}

impl CompanionFallback {
    pub fn for_interface(family: Option<&str>) -> Self {
        let lists = companions_of(family)
            .iter()
            .map(|&(platform, companion)| (platform, [companion, platform]))
            .collect();
        Self { lists }
    }

    /// The list to use where the platform would use `base`. Every list the
    /// platform answers with for a script a companion covers is one name
    /// long (`unix.rs`), which is the case handled; any other list is kept.
    fn substitute<'a>(&'a self, base: &'a [&'static str]) -> &'a [&'static str] {
        match base {
            [only] => self.lists.get(only).map(|l| l.as_slice()).unwrap_or(base),
            _ => base,
        }
    }
}

impl Fallback for CompanionFallback {
    fn common_fallback(&self) -> &[&'static str] {
        PlatformFallback.common_fallback()
    }

    fn forbidden_fallback(&self) -> &[&'static str] {
        PlatformFallback.forbidden_fallback()
    }

    fn script_fallback(&self, script: unicode_script::Script, locale: &str) -> &[&'static str] {
        self.substitute(PlatformFallback.script_fallback(script, locale))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use unicode_script::Script;

    #[test]
    fn plex_puts_its_companion_first_and_keeps_noto_behind_it() {
        let fb = CompanionFallback::for_interface(Some("IBM Plex Sans"));
        assert_eq!(
            fb.script_fallback(Script::Arabic, "en-US"),
            ["IBM Plex Sans Arabic", "Noto Sans Arabic"]
        );
        assert_eq!(
            fb.script_fallback(Script::Hebrew, "en-US"),
            ["IBM Plex Sans Hebrew", "Noto Sans Hebrew"]
        );
        assert_eq!(
            fb.script_fallback(Script::Thai, "en-US"),
            ["IBM Plex Sans Thai", "Noto Sans Thai"]
        );
        assert_eq!(
            fb.script_fallback(Script::Devanagari, "en-US"),
            ["IBM Plex Sans Devanagari", "Noto Sans Devanagari"]
        );
        // Han follows the locale (cosmic-text's Han unification); kana and
        // Hangul pick their own region whatever the locale.
        assert_eq!(
            fb.script_fallback(Script::Han, "en-US"),
            ["IBM Plex Sans SC", "Noto Sans CJK SC"]
        );
        assert_eq!(fb.script_fallback(Script::Han, "ja"), ["IBM Plex Sans JP", "Noto Sans CJK JP"]);
        assert_eq!(
            fb.script_fallback(Script::Han, "zh-TW"),
            ["IBM Plex Sans TC", "Noto Sans CJK TC"]
        );
        assert_eq!(
            fb.script_fallback(Script::Han, "zh-HK"),
            ["IBM Plex Sans TC", "Noto Sans CJK HK"]
        );
        assert_eq!(
            fb.script_fallback(Script::Hiragana, "en-US"),
            ["IBM Plex Sans JP", "Noto Sans CJK JP"]
        );
        assert_eq!(
            fb.script_fallback(Script::Hangul, "en-US"),
            ["IBM Plex Sans KR", "Noto Sans CJK KR"]
        );
    }

    #[test]
    fn scripts_without_a_companion_and_other_families_are_the_platform_lists() {
        let plex = CompanionFallback::for_interface(Some("ibm plex sans"));
        for script in [Script::Armenian, Script::Georgian, Script::Bengali, Script::Latin] {
            assert_eq!(
                plex.script_fallback(script, "en-US"),
                PlatformFallback.script_fallback(script, "en-US")
            );
        }
        for family in [None, Some("Inter"), Some("Noto Sans"), Some("IBM Plex Mono")] {
            let fb = CompanionFallback::for_interface(family);
            assert!(companions_of(family).is_empty());
            for script in [Script::Arabic, Script::Han, Script::Hangul] {
                assert_eq!(
                    fb.script_fallback(script, "en-US"),
                    PlatformFallback.script_fallback(script, "en-US")
                );
            }
        }
        assert_eq!(plex.common_fallback(), PlatformFallback.common_fallback());
    }

    #[test]
    fn every_name_a_companion_replaces_is_one_the_platform_asks_for() {
        // `substitute` handles one-name platform lists only; if cosmic-text
        // ever renames or lengthens one of these, this fails rather than the
        // companion silently never being consulted.
        let asked: Vec<&str> = [
            (Script::Arabic, "en-US"),
            (Script::Hebrew, "en-US"),
            (Script::Devanagari, "en-US"),
            (Script::Thai, "en-US"),
            (Script::Han, "ja"),
            (Script::Han, "ko"),
            (Script::Han, "zh-CN"),
            (Script::Han, "zh-TW"),
            (Script::Han, "zh-HK"),
        ]
        .iter()
        .flat_map(|(s, l)| PlatformFallback.script_fallback(*s, l).to_vec())
        .collect();
        for (_, list) in COMPANIONS {
            for (platform, _) in *list {
                assert!(asked.contains(platform), "{platform} is never asked for");
            }
        }
    }
}
