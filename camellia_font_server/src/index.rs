// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! The served collection: every face, grouped into families, in list order.
//!
//! Pure: built from [`FaceRecord`]s (what each file says about itself) and the
//! [`Catalog`] (what it cannot). A face's id is its position in list order, so
//! `ListTypefaces` is a walk over ids and needs no sort per request.

use crate::catalog::{Catalog, Generic};
use crate::charset::Coverage;
use std::collections::HashMap;

/// Folds a family name for lookup: case-insensitive, whitespace-insensitive,
/// so "noto sans symbols 2" finds "Noto Sans Symbols2".
pub fn fold(name: &str) -> String {
    name.chars().filter(|c| !c.is_whitespace()).flat_map(char::to_lowercase).collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Slant {
    Upright,
    Italic,
    Oblique,
}

/// `fuchsia.fonts/Style2` with every field present. `width` is the FIDL's
/// 1..=9 scale (5 = normal), which is also OpenType's `usWidthClass`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Style {
    pub slant: Slant,
    pub weight: u16,
    pub width: u16,
}

impl Default for Style {
    fn default() -> Self {
        Self { slant: Slant::Upright, weight: 400, width: 5 }
    }
}

/// What one face in one file says about itself.
#[derive(Debug, Clone)]
pub struct FaceRecord {
    pub asset_id: u32,
    pub font_index: u32,
    pub family: String,
    pub postscript_name: String,
    pub full_name: String,
    pub style: Style,
    pub monospaced: bool,
    /// Lazy; identical sets are shared by content.
    pub coverage: Coverage,
}

pub type FaceId = usize;
pub type FamilyId = usize;

#[derive(Debug, Clone)]
pub struct Face {
    pub record: FaceRecord,
    pub family: FamilyId,
}

#[derive(Debug, Clone)]
pub struct Family {
    pub name: String,
    pub aliases: Vec<String>,
    pub generic: Option<Generic>,
    pub languages: Vec<String>,
    pub fallback: bool,
    pub starred: bool,
    /// K8: the catalog's preview sample, if any.
    pub preview: Option<String>,
    /// Faces of this family, in list order (width, slant, weight).
    pub faces: Vec<FaceId>,
}

#[derive(Debug, Default)]
pub struct Index {
    faces: Vec<Face>,
    families: Vec<Family>,
    by_name: HashMap<String, FamilyId>,
    by_postscript: HashMap<String, FaceId>,
    by_full_name: HashMap<String, FaceId>,
    default_sans: Option<FamilyId>,
    fallback_chain: Vec<FamilyId>,
    problems: Vec<String>,
}

impl Index {
    pub fn build(records: Vec<FaceRecord>, catalog: &Catalog) -> Self {
        // Group by the family name the file gives, folded, keeping the first
        // spelling seen as the canonical one.
        let mut groups: Vec<(String, Vec<FaceRecord>)> = Vec::new();
        let mut group_of: HashMap<String, usize> = HashMap::new();
        for record in records {
            let key = fold(&record.family);
            let i = *group_of.entry(key).or_insert_with(|| {
                groups.push((record.family.clone(), Vec::new()));
                groups.len() - 1
            });
            groups[i].1.push(record);
        }

        let hints: HashMap<String, &crate::catalog::FamilyHints> =
            catalog.families.iter().map(|h| (fold(&h.name), h)).collect();
        let starred_rank: HashMap<String, usize> =
            catalog.starred.iter().enumerate().map(|(i, n)| (fold(n), i)).collect();

        // Starred families first in catalog order, then the rest by name.
        groups.sort_by(|(a, _), (b, _)| {
            let (ra, rb) = (starred_rank.get(&fold(a)), starred_rank.get(&fold(b)));
            match (ra, rb) {
                (Some(x), Some(y)) => x.cmp(y),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => fold(a).cmp(&fold(b)).then_with(|| a.cmp(b)),
            }
        });

        let mut index = Index::default();
        for (name, mut records) in groups {
            records.sort_by_key(|r| (r.style.width, r.style.slant, r.style.weight, r.asset_id));
            let family_id = index.families.len();
            let hint = hints.get(&fold(&name)).copied();
            let monospaced = records.iter().all(|r| r.monospaced);
            let mut family = Family {
                name: name.clone(),
                aliases: hint.map(|h| h.aliases.clone()).unwrap_or_default(),
                generic: hint.and_then(|h| h.generic).or(if monospaced {
                    Some(Generic::Monospace)
                } else {
                    None
                }),
                languages: hint.map(|h| h.languages.clone()).unwrap_or_default(),
                fallback: hint.map(|h| h.fallback).unwrap_or(true),
                starred: starred_rank.contains_key(&fold(&name)),
                preview: hint.and_then(|h| h.preview.clone()),
                faces: Vec::new(),
            };
            for record in records {
                let id = index.faces.len();
                index.by_postscript.entry(record.postscript_name.clone()).or_insert(id);
                index.by_full_name.entry(record.full_name.clone()).or_insert(id);
                family.faces.push(id);
                index.faces.push(Face { record, family: family_id });
            }
            index.by_name.insert(fold(&name), family_id);
            index.families.push(family);
        }
        // Aliases second, so a real family name always wins a collision.
        for (id, family) in index.families.iter().enumerate() {
            for alias in &family.aliases {
                index.by_name.entry(fold(alias)).or_insert(id);
            }
        }

        let mut problems = Vec::new();
        for hint in &catalog.families {
            if !index.by_name.contains_key(&fold(&hint.name)) {
                problems.push(format!("catalog family '{}' is not in the collection", hint.name));
            }
        }
        for name in catalog.starred.iter().chain(&catalog.fallback_chain) {
            if index.family_id(name).is_none() {
                problems.push(format!("catalog list names '{name}', not in the collection"));
            }
        }
        index.default_sans = index.family_id(&catalog.default_sans);
        if index.default_sans.is_none() {
            problems
                .push(format!("default_sans '{}' is not in the collection", catalog.default_sans));
        }
        index.fallback_chain =
            catalog.fallback_chain.iter().filter_map(|n| index.family_id(n)).collect();
        index.problems = problems;
        index
    }

    /// A family by name or alias, ignoring case and whitespace.
    pub fn family_id(&self, name: &str) -> Option<FamilyId> {
        self.by_name.get(&fold(name)).copied()
    }

    pub fn family(&self, id: FamilyId) -> &Family {
        &self.families[id]
    }

    pub fn families(&self) -> &[Family] {
        &self.families
    }

    pub fn face(&self, id: FaceId) -> &Face {
        &self.faces[id]
    }

    pub fn faces(&self) -> &[Face] {
        &self.faces
    }

    pub fn by_postscript_name(&self, name: &str) -> Option<FaceId> {
        self.by_postscript.get(name).copied()
    }

    pub fn by_full_name(&self, name: &str) -> Option<FaceId> {
        self.by_full_name.get(name).copied()
    }

    pub fn default_sans(&self) -> Option<FamilyId> {
        self.default_sans
    }

    pub fn fallback_chain(&self) -> &[FamilyId] {
        &self.fallback_chain
    }

    /// Catalog entries naming families the files do not provide.
    pub fn catalog_problems(&self) -> &[String] {
        &self.problems
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::charset::CharSet;

    pub(crate) fn record(
        asset: u32,
        family: &str,
        weight: u16,
        slant: Slant,
        cps: &[u32],
    ) -> FaceRecord {
        FaceRecord {
            asset_id: asset,
            font_index: 0,
            family: family.to_string(),
            postscript_name: format!("{}-{weight}{slant:?}", family.replace(' ', "")),
            full_name: format!("{family} {weight} {slant:?}"),
            style: Style { slant, weight, width: 5 },
            monospaced: false,
            coverage: Coverage::ready(CharSet::from_code_points(cps.iter().copied())),
        }
    }

    pub(crate) fn catalog(text: &str) -> Catalog {
        Catalog::parse(text).unwrap()
    }

    #[test]
    fn fold_ignores_case_and_spaces() {
        assert_eq!(fold("Noto Sans Symbols 2"), fold("noto sans symbols2"));
    }

    #[test]
    fn starred_families_come_first_in_catalog_order_then_by_name() {
        let index = Index::build(
            vec![
                record(0, "Zeta", 400, Slant::Upright, &[]),
                record(1, "Alpha", 400, Slant::Upright, &[]),
                record(2, "Mid", 400, Slant::Upright, &[]),
                record(3, "Beta", 400, Slant::Upright, &[]),
            ],
            &catalog(
                r#"(default_sans: "Mid", starred: ["Mid", "Zeta"], fallback_chain: [],
                    families: [])"#,
            ),
        );
        let names: Vec<_> = index.families().iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["Mid", "Zeta", "Alpha", "Beta"]);
        assert!(index.family(0).starred && !index.family(2).starred);
        // Face ids follow the same order.
        assert_eq!(index.face(0).record.family, "Mid");
    }

    #[test]
    fn faces_within_a_family_are_ordered_by_slant_then_weight() {
        let index = Index::build(
            vec![
                record(0, "A", 700, Slant::Italic, &[]),
                record(1, "A", 700, Slant::Upright, &[]),
                record(2, "A", 400, Slant::Upright, &[]),
            ],
            &catalog(r#"(default_sans: "A", starred: ["A"], fallback_chain: [], families: [])"#),
        );
        let order: Vec<_> = index.faces().iter().map(|f| f.record.asset_id).collect();
        assert_eq!(order, [2, 1, 0]);
    }

    #[test]
    fn aliases_resolve_and_never_shadow_a_real_family() {
        let index = Index::build(
            vec![
                record(0, "Noto Naskh Arabic UI", 400, Slant::Upright, &[]),
                record(1, "Real", 400, Slant::Upright, &[]),
            ],
            &catalog(
                r#"(default_sans: "Real", starred: ["Real"], fallback_chain: [],
                    families: [(name: "Noto Naskh Arabic UI", aliases: ["Noto Sans Arabic", "Real"])])"#,
            ),
        );
        assert_eq!(index.family_id("noto sans arabic"), index.family_id("Noto Naskh Arabic UI"));
        assert_eq!(index.family(index.family_id("Real").unwrap()).name, "Real");
    }

    #[test]
    fn catalog_names_missing_from_the_files_are_reported() {
        let index = Index::build(
            vec![record(0, "A", 400, Slant::Upright, &[])],
            &catalog(
                r#"(default_sans: "Gone", starred: ["A"], fallback_chain: ["Nope"],
                    families: [(name: "Missing")])"#,
            ),
        );
        assert_eq!(index.catalog_problems().len(), 3, "{:?}", index.catalog_problems());
        assert!(index.default_sans().is_none());
    }
}
