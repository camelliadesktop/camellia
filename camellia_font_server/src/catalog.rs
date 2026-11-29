// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! `catalog.ron`: the only hand-written facts about the collection.
//!
//! Everything a font file can say about itself (names, styles, coverage) is
//! parsed from the file. The catalog adds what a file cannot: which names
//! clients ask for that the file does not carry (aliases), which families a
//! picker lists first (starred), the generic family, the languages a regional
//! CJK family is for, the order code-point fallback walks, and which families
//! must never be a fallback (an icon font answers code points with pictures).

use serde::Deserialize;
use std::collections::HashSet;

/// `fuchsia.fonts/GenericFontFamily`, as data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
pub enum Generic {
    Serif,
    SansSerif,
    Monospace,
    Cursive,
    Fantasy,
    SystemUi,
    Emoji,
    Math,
    Fangsong,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct FamilyHints {
    /// The family name exactly as the font's `name` table gives it (what
    /// fontdb registers, and so what clients see).
    pub name: String,
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default)]
    pub generic: Option<Generic>,
    /// BCP-47 tags this family is the right face for (the CJK regional sets).
    #[serde(default)]
    pub languages: Vec<String>,
    /// `false` keeps the family out of code-point fallback entirely.
    #[serde(default = "default_true")]
    pub fallback: bool,
    /// K8: the sample a font picker draws the family in, where its scripts
    /// give no sensible one (emoji; an icon font's ligature words).
    #[serde(default)]
    pub preview: Option<String>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Catalog {
    /// The family an empty query answers with, and the first starred one.
    pub default_sans: String,
    /// Families listed first, in this order.
    pub starred: Vec<String>,
    pub families: Vec<FamilyHints>,
    /// Families walked, in order, when a code point is not in the requested
    /// family or its generic.
    pub fallback_chain: Vec<String>,
    /// K7b: families a picker folds into another (`groups.rs`).
    #[serde(default)]
    pub groups: Vec<GroupHints>,
}

/// K7b: `members` are shown as part of `name`, not as families of their own.
/// What belongs together is a fact a file cannot state: Noto Naskh Arabic UI
/// is part of Noto Sans, while Roboto Mono is not part of Roboto.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct GroupHints {
    pub name: String,
    pub members: Vec<String>,
}

impl Catalog {
    pub fn parse(text: &str) -> Result<Self, ron::error::SpannedError> {
        ron::from_str(text)
    }

    /// Internal consistency only; whether the names exist in the files is the
    /// index's question ([`crate::index::Index::catalog_problems`]).
    pub fn validate(&self) -> Vec<String> {
        let mut problems = Vec::new();
        let mut seen = HashSet::new();
        for hints in &self.families {
            if !seen.insert(crate::index::fold(&hints.name)) {
                problems.push(format!("family '{}' listed twice", hints.name));
            }
        }
        // An alias must not shadow a family, and must be unique itself.
        for hints in &self.families {
            for alias in &hints.aliases {
                if !seen.insert(crate::index::fold(alias)) {
                    problems.push(format!("alias '{alias}' of '{}' collides", hints.name));
                }
            }
        }
        for (what, list) in [("starred", &self.starred), ("fallback_chain", &self.fallback_chain)] {
            let mut once = HashSet::new();
            for name in list {
                if !once.insert(crate::index::fold(name)) {
                    problems.push(format!("'{name}' twice in {what}"));
                }
            }
        }
        if self.starred.first().map(|s| crate::index::fold(s))
            != Some(crate::index::fold(&self.default_sans))
        {
            problems.push("default_sans must be the first starred family".to_string());
        }
        problems
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PACKAGED: &str = include_str!("../data/catalog.ron");

    #[test]
    fn the_packaged_catalog_parses_and_is_consistent() {
        let catalog = Catalog::parse(PACKAGED).expect("catalog.ron parses");
        assert_eq!(catalog.validate(), Vec::<String>::new());
        assert!(!catalog.fallback_chain.is_empty());
    }

    #[test]
    fn defaults_apply_to_omitted_fields() {
        let catalog = Catalog::parse(
            r#"(default_sans: "A", starred: ["A"], fallback_chain: [],
                families: [(name: "A")])"#,
        )
        .unwrap();
        let a = &catalog.families[0];
        assert!(a.fallback);
        assert!(a.aliases.is_empty() && a.languages.is_empty() && a.generic.is_none());
    }

    #[test]
    fn validate_catches_collisions_and_a_misplaced_default() {
        let catalog = Catalog::parse(
            r#"(default_sans: "B", starred: ["A", "A"], fallback_chain: [],
                families: [(name: "A", aliases: ["b x"]), (name: "B X")])"#,
        )
        .unwrap();
        let problems = catalog.validate();
        assert_eq!(problems.len(), 3, "{problems:?}");
    }
}
