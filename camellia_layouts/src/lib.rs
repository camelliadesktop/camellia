// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! A12b: the shipped keyboard layouts as the panel and Settings show them:
//! each one's code and its name in the reader's language
//! (documentation/g8_n0_intl_design.md §10).

camellia_l10n::catalogue!();

mod names;

pub use names::LAYOUTS;

/// The name of the layout `name` (its xkb name, `"gr"`): "Greek". `None` for
/// one this build does not ship.
pub fn title(name: &str) -> Option<String> {
    let id = format!("layout-{name}");
    let loader = l10n::CATALOGUE.loader();
    loader.has(&id).then(|| loader.get(&id))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The names, and the window manager's tables, are one set.
    #[test]
    fn every_layout_has_a_title_and_a_table() {
        let tables = include_str!("../../camellia_wm/src/layout_data/generated.rs");
        assert_eq!(tables.matches("Layout { name: ").count(), LAYOUTS.len());
        for (name, label) in LAYOUTS {
            assert!(title(name).is_some(), "{name} has no title");
            assert!(
                tables.contains(&format!("name: \"{name}\", label: \"{label}\"")),
                "{name} is not in the window manager's tables"
            );
        }
        assert_eq!(title("gr").as_deref(), Some("Greek"));
        assert_eq!(title("xx"), None);
    }
}
