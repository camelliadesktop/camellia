// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! G6a: what the Settings app **shows** for a stored value. Pure.
//!
//! The configuration and the theme store speak in identifiers (`camellia-dark`,
//! `bottom`, `LEFTALT`), which every reader and `settings-ctl` rely on, so they
//! do not change; this module is the one place that turns them into words. A
//! table covers the names Camellia ships where capitalisation alone would be
//! wrong (a brand, an accent, a key name, a phrase); anything else -- an
//! imported theme, a future option -- falls back to title-casing its words.
//!
//! Design: [documentation/g6a_display_names_and_themes.md](../../documentation/g6a_display_names_and_themes.md).

/// The bundled themes' names.
const THEMES: &[(&str, &str)] = &[
    ("camellia-dark", "Camellia Dark"),
    ("camellia-light", "Camellia Light"),
    ("cosmic-dark", "COSMIC Dark"),
    ("cosmic-light", "COSMIC Light"),
];

/// Enum options whose label is more than their capitalised value.
const OPTIONS: &[(&str, &str)] = &[
    // `mod_key`
    ("LEFTALT", "Left Alt"),
    ("RIGHTALT", "Right Alt"),
    ("LEFTMETA", "Left Super"),
    ("RIGHTMETA", "Right Super"),
    ("LEFTCTRL", "Left Ctrl"),
    ("CAPSLOCK", "Caps Lock"),
    // `scale.content_mode`
    ("none", "Sharp (1:1)"),
    ("flatland", "Scaled to fit"),
    // `dock.autohide`
    ("never", "Always visible"),
    ("always", "Always hide"),
    ("dodge", "Hide when overlapped"),
    // `background.scaling`
    ("zoom", "Fill screen"),
    ("fit", "Fit to screen"),
    // G4b: `input.pointer_size`
    ("small", "Small"),
    ("regular", "Regular"),
    ("large", "Large"),
    ("extra_large", "Extra large"),
];

/// Title-case the words of an identifier: `my-theme_v2` -> `My Theme V2`.
fn words(name: &str) -> String {
    name.split(['-', '_', ' '])
        .filter(|w| !w.is_empty())
        .map(|w| {
            let lower = w.to_lowercase();
            let mut chars = lower.chars();
            match chars.next() {
                Some(c) => c.to_uppercase().chain(chars).collect::<String>(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// What a theme is called in the UI.
pub fn theme_label(name: &str) -> String {
    THEMES
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, l)| l.to_string())
        .unwrap_or_else(|| words(name))
}

/// What an enum option is called in the UI.
pub fn option_label(value: &str) -> String {
    OPTIONS
        .iter()
        .find(|(v, _)| *v == value)
        .map(|(_, l)| l.to_string())
        .unwrap_or_else(|| words(value))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_themes_read_as_names() {
        assert_eq!(theme_label("camellia-dark"), "Camellia Dark");
        assert_eq!(theme_label("cosmic-light"), "COSMIC Light");
        assert_eq!(theme_label("cosmic-light"), "COSMIC Light");
    }

    #[test]
    fn an_unknown_name_is_title_cased() {
        assert_eq!(theme_label("my-new_theme"), "My New Theme");
        assert_eq!(option_label("bottom"), "Bottom");
        assert_eq!(option_label("stretch"), "Stretch");
        assert_eq!(words("--x--"), "X");
    }

    /// Every option the pages can show has a label that is not its stored
    /// value, so no raw identifier reaches the screen.
    #[test]
    fn every_schema_option_has_a_real_label() {
        for r in crate::schema::ROWS {
            if let crate::schema::Kind::Enum(options) = r.kind {
                for o in options {
                    let l = option_label(o);
                    assert_ne!(&l, o, "{}: {o} would be shown raw", r.path);
                    assert!(l.chars().next().is_some_and(char::is_uppercase), "{}: {l}", r.path);
                }
            }
        }
    }

    #[test]
    fn every_listed_theme_differs_from_its_id() {
        for (id, label) in THEMES {
            assert_ne!(id, label);
        }
    }
}
