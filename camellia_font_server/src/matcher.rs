// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! `GetTypeface` and `ListTypefaces` over an [`Index`], as pure functions.
//!
//! Resolution order (design doc §2): exact names; the requested family's faces
//! that cover every code point; else fallback through the generic family, the
//! catalog chain and finally every face; then language narrowing; then the
//! nearest style.

use crate::catalog::Generic;
use crate::index::{FaceId, FamilyId, Index, Slant, Style, fold};

/// A requested style; absent fields take the FIDL defaults.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StyleRequest {
    pub slant: Option<Slant>,
    pub weight: Option<u16>,
    pub width: Option<u16>,
}

impl StyleRequest {
    fn resolved(&self) -> Style {
        let d = Style::default();
        Style {
            slant: self.slant.unwrap_or(d.slant),
            weight: self.weight.unwrap_or(d.weight),
            width: self.width.unwrap_or(d.width),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Query {
    pub family: Option<String>,
    pub style: StyleRequest,
    pub languages: Vec<String>,
    pub code_points: Vec<u32>,
    pub fallback_family: Option<Generic>,
    pub postscript_name: Option<String>,
    pub full_name: Option<String>,
    pub exact_family: bool,
    pub exact_style: bool,
}

pub fn match_typeface(index: &Index, q: &Query) -> Option<FaceId> {
    // 1. Exact names short-circuit everything else, as the FIDL specifies.
    if let Some(name) = &q.postscript_name {
        return index.by_postscript_name(name);
    }
    if let Some(name) = &q.full_name {
        return index.by_full_name(name);
    }

    let covers = |id: &FaceId| index.face(*id).record.coverage.contains_all(&q.code_points);
    let faces_of = |family: FamilyId| -> Vec<FaceId> {
        index.family(family).faces.iter().copied().filter(covers).collect()
    };

    // 2. The requested family.
    let requested = q.family.as_deref().and_then(|n| index.family_id(n));
    let mut candidates = requested.map(faces_of).unwrap_or_default();

    // 3. Fallback.
    if candidates.is_empty() {
        if q.exact_family && q.family.is_some() {
            return None;
        }
        candidates = fallback_candidates(index, q, requested, &faces_of);
    }
    if candidates.is_empty() {
        return None;
    }

    // 4. Language narrowing, in preference order.
    for lang in &q.languages {
        let narrowed: Vec<FaceId> = candidates
            .iter()
            .copied()
            .filter(|&id| {
                index.family(index.face(id).family).languages.iter().any(|l| lang_matches(l, lang))
            })
            .collect();
        if !narrowed.is_empty() {
            candidates = narrowed;
            break;
        }
    }

    // Candidates may span families (fallback); style matching runs within the
    // first family represented, which is the highest-priority one.
    let first_family = index.face(candidates[0]).family;
    candidates.retain(|&id| index.face(id).family == first_family);

    // 5. Style.
    let want = q.style.resolved();
    if q.exact_style {
        return candidates.into_iter().find(|&id| index.face(id).record.style == want);
    }
    best_style(index, &candidates, want)
}

fn fallback_candidates(
    index: &Index,
    q: &Query,
    requested: Option<FamilyId>,
    faces_of: &dyn Fn(FamilyId) -> Vec<FaceId>,
) -> Vec<FaceId> {
    let eligible = |f: FamilyId| index.family(f).fallback && Some(f) != requested;

    // With no code points there is nothing to cover: answer the generic's
    // first family, else the default sans.
    let generic = q.fallback_family.or_else(|| requested.and_then(|f| index.family(f).generic));
    if q.code_points.is_empty() {
        let family = generic
            .and_then(|g| {
                index.fallback_chain().iter().copied().find(|&f| index.family(f).generic == Some(g))
            })
            .or_else(|| index.default_sans());
        return family.map(faces_of).unwrap_or_default();
    }

    // The generic's families in chain order, then the chain, then everything.
    let mut order: Vec<FamilyId> = Vec::new();
    if let Some(g) = generic {
        order.extend(
            index.fallback_chain().iter().copied().filter(|&f| index.family(f).generic == Some(g)),
        );
    }
    order.extend(index.fallback_chain().iter().copied());
    order.extend(0..index.families().len());

    // A family made for a requested language wins over an earlier one that
    // merely covers the code points (Han in a `ja` query is Japanese).
    for lang in &q.languages {
        for &family in &order {
            if eligible(family)
                && index.family(family).languages.iter().any(|l| lang_matches(l, lang))
            {
                let faces = faces_of(family);
                if !faces.is_empty() {
                    return faces;
                }
            }
        }
    }
    for family in order {
        if !eligible(family) {
            continue;
        }
        let faces = faces_of(family);
        if !faces.is_empty() {
            return faces;
        }
    }
    Vec::new()
}

/// `family_lang` is a catalog tag; it matches a requested tag that equals it
/// or extends it (`zh-Hans` matches `zh-Hans-CN`).
fn lang_matches(family_lang: &str, requested: &str) -> bool {
    requested.eq_ignore_ascii_case(family_lang)
        || (requested.len() > family_lang.len()
            && requested[..family_lang.len()].eq_ignore_ascii_case(family_lang)
            && requested.as_bytes()[family_lang.len()] == b'-')
}

/// CSS-style nearest match: width first, then slant, then weight.
fn best_style(index: &Index, candidates: &[FaceId], want: Style) -> Option<FaceId> {
    let style = |id: FaceId| index.face(id).record.style;

    // Width: exact, else narrower first when normal-or-narrower was asked for,
    // wider first otherwise.
    let width = candidates.iter().map(|&id| style(id).width).min_by_key(|&w| {
        let narrower_first = want.width <= 5;
        let (dist, wrong_side) =
            (w.abs_diff(want.width), if narrower_first { w > want.width } else { w < want.width });
        (wrong_side && w != want.width, dist)
    })?;
    let pool: Vec<FaceId> =
        candidates.iter().copied().filter(|&id| style(id).width == width).collect();

    // Slant preference order.
    let slant_order: &[Slant] = match want.slant {
        Slant::Italic => &[Slant::Italic, Slant::Oblique, Slant::Upright],
        Slant::Oblique => &[Slant::Oblique, Slant::Italic, Slant::Upright],
        Slant::Upright => &[Slant::Upright, Slant::Oblique, Slant::Italic],
    };
    let slant =
        slant_order.iter().copied().find(|s| pool.iter().any(|&id| style(id).slant == *s))?;
    pool.into_iter()
        .filter(|&id| style(id).slant == slant)
        .min_by_key(|&id| weight_rank(want.weight, style(id).weight))
}

/// Sort key for CSS font-weight matching (CSS Fonts 4, §5.2): for 400-500,
/// up to 500 then lighter then heavier; below 400, lighter then heavier;
/// above 500, heavier then lighter.
fn weight_rank(want: u16, have: u16) -> (u8, u16) {
    if have == want {
        return (0, 0);
    }
    if (400..=500).contains(&want) {
        if have > want && have <= 500 {
            (1, have - want)
        } else if have < want {
            (2, want - have)
        } else {
            (3, have - want)
        }
    } else if want < 400 {
        if have < want { (1, want - have) } else { (2, have - want) }
    } else if have > want {
        (1, have - want)
    } else {
        (2, want - have)
    }
}

/// `ListTypefaces` filters; every present field must match.
#[derive(Debug, Clone, Default)]
pub struct ListFilter {
    pub family: Option<String>,
    pub family_substring: bool,
    pub slant: Option<(Slant, Slant)>,
    pub weight: Option<(u16, u16)>,
    pub width: Option<(u16, u16)>,
    pub languages: Vec<String>,
    pub code_points: Vec<u32>,
    pub generic: Option<Generic>,
}

pub fn list_typefaces(index: &Index, filter: &ListFilter) -> Vec<FaceId> {
    let wanted = filter.family.as_deref().map(fold);
    index
        .faces()
        .iter()
        .enumerate()
        .filter(|(_, face)| {
            let family = index.family(face.family);
            let s = face.record.style;
            let name_ok = match &wanted {
                None => true,
                Some(w) => std::iter::once(&family.name).chain(&family.aliases).any(|n| {
                    let n = fold(n);
                    if filter.family_substring { n.contains(w.as_str()) } else { n == *w }
                }),
            };
            name_ok
                && filter.slant.is_none_or(|(lo, hi)| lo <= s.slant && s.slant <= hi)
                && filter.weight.is_none_or(|(lo, hi)| lo <= s.weight && s.weight <= hi)
                && filter.width.is_none_or(|(lo, hi)| lo <= s.width && s.width <= hi)
                && filter
                    .languages
                    .iter()
                    .all(|l| family.languages.iter().any(|fl| lang_matches(fl, l)))
                && face.record.coverage.contains_all(&filter.code_points)
                && filter.generic.is_none_or(|g| family.generic == Some(g))
        })
        .map(|(id, _)| id)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::tests::{catalog, record};

    const LATIN: &[u32] = &[0x41, 0x42, 0x61];
    const HEBREW: &[u32] = &[0x5D0, 0x5D1];
    const HAN: &[u32] = &[0x4E2D];

    fn index() -> Index {
        Index::build(
            vec![
                record(0, "Roboto", 400, Slant::Upright, LATIN),
                record(1, "Roboto", 700, Slant::Upright, LATIN),
                record(2, "Roboto", 300, Slant::Upright, LATIN),
                record(3, "Roboto", 400, Slant::Italic, LATIN),
                record(4, "Roboto Mono", 400, Slant::Upright, LATIN),
                record(5, "Noto Sans Hebrew", 400, Slant::Upright, HEBREW),
                record(6, "Material Icons", 400, Slant::Upright, HEBREW),
                record(7, "Noto Sans CJK SC", 400, Slant::Upright, HAN),
                record(8, "Noto Sans CJK JP", 400, Slant::Upright, HAN),
                record(9, "Noto Serif CJK SC", 400, Slant::Upright, HAN),
            ],
            &catalog(
                r#"(default_sans: "Roboto", starred: ["Roboto"],
                    fallback_chain: ["Roboto", "Noto Sans Hebrew", "Noto Sans CJK SC",
                                     "Noto Sans CJK JP", "Noto Serif CJK SC", "Roboto Mono"],
                    families: [
                        (name: "Roboto", generic: Some(SansSerif)),
                        (name: "Roboto Mono", generic: Some(Monospace)),
                        (name: "Noto Sans Hebrew", generic: Some(SansSerif)),
                        (name: "Material Icons", fallback: false),
                        (name: "Noto Sans CJK SC", generic: Some(SansSerif), languages: ["zh-Hans", "zh"]),
                        (name: "Noto Sans CJK JP", generic: Some(SansSerif), languages: ["ja"]),
                        (name: "Noto Serif CJK SC", generic: Some(Serif), languages: ["zh-Hans"]),
                    ])"#,
            ),
        )
    }

    fn asset(index: &Index, q: &Query) -> Option<u32> {
        match_typeface(index, q).map(|id| index.face(id).record.asset_id)
    }

    fn family(name: &str) -> Query {
        Query { family: Some(name.to_string()), ..Default::default() }
    }

    #[test]
    fn a_named_family_gets_its_regular_face() {
        let index = index();
        assert_eq!(asset(&index, &family("roboto")), Some(0));
        assert_eq!(asset(&index, &family("Roboto Mono")), Some(4));
    }

    #[test]
    fn weight_follows_css_rules() {
        let index = index();
        let at = |w| {
            asset(
                &index,
                &Query {
                    style: StyleRequest { weight: Some(w), ..Default::default() },
                    ..family("Roboto")
                },
            )
        };
        assert_eq!(at(700), Some(1));
        assert_eq!(at(600), Some(1), "above 500: heavier first");
        assert_eq!(at(500), Some(0), "400-500: lighter before heavier");
        assert_eq!(at(350), Some(2), "below 400: lighter first");
        assert_eq!(at(100), Some(2));
    }

    #[test]
    fn slant_prefers_italic_then_falls_back_to_upright() {
        let index = index();
        let italic = Query {
            style: StyleRequest { slant: Some(Slant::Italic), ..Default::default() },
            ..family("Roboto")
        };
        assert_eq!(asset(&index, &italic), Some(3));
        let bold_italic = Query {
            style: StyleRequest {
                slant: Some(Slant::Italic),
                weight: Some(700),
                ..Default::default()
            },
            ..family("Roboto")
        };
        assert_eq!(asset(&index, &bold_italic), Some(3), "slant outranks weight");
        let mono_italic = Query {
            style: StyleRequest { slant: Some(Slant::Italic), ..Default::default() },
            ..family("Roboto Mono")
        };
        assert_eq!(asset(&index, &mono_italic), Some(4));
    }

    #[test]
    fn exact_style_refuses_an_approximation() {
        let index = index();
        let q = Query {
            style: StyleRequest { weight: Some(600), ..Default::default() },
            exact_style: true,
            ..family("Roboto")
        };
        assert_eq!(asset(&index, &q), None);
    }

    #[test]
    fn code_points_fall_back_through_the_chain_skipping_excluded_families() {
        let index = index();
        let q = Query { code_points: HEBREW.to_vec(), ..family("Roboto") };
        assert_eq!(
            asset(&index, &q),
            Some(5),
            "Material Icons covers it too, but is fallback: false"
        );
    }

    #[test]
    fn exact_family_disables_fallback() {
        let index = index();
        let q = Query { code_points: HEBREW.to_vec(), exact_family: true, ..family("Roboto") };
        assert_eq!(asset(&index, &q), None);
    }

    #[test]
    fn a_bare_code_point_probe_finds_a_covering_face() {
        let index = index();
        let q = Query {
            code_points: HAN.to_vec(),
            fallback_family: Some(Generic::SansSerif),
            ..Default::default()
        };
        assert_eq!(asset(&index, &q), Some(7), "the chain's first CJK sans");
    }

    #[test]
    fn the_fallback_generic_is_honoured_before_the_chain() {
        let index = index();
        let q = Query {
            code_points: HAN.to_vec(),
            fallback_family: Some(Generic::Serif),
            ..Default::default()
        };
        assert_eq!(asset(&index, &q), Some(9));
    }

    #[test]
    fn languages_pick_the_regional_face() {
        let index = index();
        let q = Query {
            code_points: HAN.to_vec(),
            languages: vec!["ja-JP".to_string()],
            ..Default::default()
        };
        assert_eq!(asset(&index, &q), Some(8));
    }

    #[test]
    fn an_unknown_family_without_code_points_answers_its_generic_or_the_default() {
        let index = index();
        assert_eq!(asset(&index, &family("Comic Sans")), Some(0));
        let mono = Query { fallback_family: Some(Generic::Monospace), ..family("Comic Sans") };
        assert_eq!(asset(&index, &mono), Some(4));
        assert_eq!(asset(&index, &Query::default()), Some(0));
    }

    #[test]
    fn uncovered_code_points_answer_nothing() {
        let index = index();
        let q = Query { code_points: vec![0x0378], ..Default::default() };
        assert_eq!(asset(&index, &q), None);
    }

    #[test]
    fn exact_names_short_circuit() {
        let index = index();
        let q =
            Query { postscript_name: Some("Roboto-700Upright".into()), ..family("Roboto Mono") };
        assert_eq!(asset(&index, &q), Some(1));
        assert_eq!(
            asset(&index, &Query { postscript_name: Some("nope".into()), ..Default::default() }),
            None
        );
    }

    #[test]
    fn list_filters_and_keeps_list_order() {
        let index = index();
        let all = list_typefaces(&index, &ListFilter::default());
        assert_eq!(all, (0..index.faces().len()).collect::<Vec<_>>());

        let bold =
            list_typefaces(&index, &ListFilter { weight: Some((600, 900)), ..Default::default() });
        assert_eq!(bold.iter().map(|&id| index.face(id).record.asset_id).collect::<Vec<_>>(), [1]);

        let sub =
            ListFilter { family: Some("cjk".into()), family_substring: true, ..Default::default() };
        assert_eq!(list_typefaces(&index, &sub).len(), 3);
        let exact = ListFilter { family: Some("cjk".into()), ..Default::default() };
        assert!(list_typefaces(&index, &exact).is_empty());

        let ja = ListFilter { languages: vec!["ja".into()], ..Default::default() };
        assert_eq!(list_typefaces(&index, &ja).len(), 1);
        let mono = ListFilter { generic: Some(Generic::Monospace), ..Default::default() };
        assert_eq!(list_typefaces(&index, &mono).len(), 1);
    }

    #[test]
    fn lang_tags_match_by_prefix_at_a_subtag_boundary() {
        assert!(lang_matches("zh-Hans", "zh-Hans-CN"));
        assert!(lang_matches("ja", "JA"));
        assert!(!lang_matches("zh", "zhx"));
        assert!(!lang_matches("zh-Hans", "zh"));
    }
}
