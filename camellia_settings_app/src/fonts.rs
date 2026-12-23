// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! K4c: the Fonts page's model. Pure: the family list from the font server
//! (K7b: grouped, with scripts, from `camellia.fonts.Manager.ListFamilies`;
//! per family from the listing if that is unavailable), the order the page
//! shows it in, and the star toggle.

use camellia_l10n::fl;

/// One family the font server lists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Family {
    pub name: String,
    /// Any face of the family is monospaced.
    pub monospace: bool,
    /// The name leaked once, for `Font::with_name` in a preview: the list is
    /// fixed for the app's life (until K4d's installs), so it is bounded.
    pub font_name: &'static str,
    /// K7b: the scripts the family (with its group's members) covers, in the
    /// server's order. Empty when the server did not say.
    pub scripts: Vec<String>,
    /// K7b: starred by default (the font catalog's list).
    pub default_star: bool,
    /// K8: the font server's own preview text, for families whose scripts
    /// give no sensible one (emoji; an icon font's ligature words).
    pub sample: Option<String>,
    /// C24: the family's upright weights, ascending. Empty when unknown.
    pub weights: Vec<u16>,
}

/// C24: a weight's name, as font menus label it.
pub fn weight_name(w: u16) -> String {
    match w {
        100 => fl!("weight-thin"),
        200 => fl!("weight-extra-light"),
        300 => fl!("weight-light"),
        400 => fl!("weight-regular"),
        450 => fl!("weight-text"),
        500 => fl!("weight-medium"),
        600 => fl!("weight-semibold"),
        700 => fl!("weight-bold"),
        800 => fl!("weight-extra-bold"),
        900 => fl!("weight-black"),
        _ => w.to_string(),
    }
}

/// C24: the weight to use from `available` when `want` is asked for: `want`
/// itself if the family has it, else Regular, else the nearest. With nothing
/// known, `want` (the server matches it as before).
pub fn pick_weight(want: u16, available: &[u16]) -> u16 {
    if available.is_empty() || available.contains(&want) {
        return want;
    }
    if available.contains(&400) {
        return 400;
    }
    *available.iter().min_by_key(|&&w| (w as i32 - want as i32).abs()).unwrap()
}

/// The preview for a family that covers Latin (and for one whose scripts are
/// unknown): Latin, Greek and Han, so a row also shows what falls back.
pub const LATIN_SAMPLE: &str = "Quick brown fox · Καμέλια · 山茶花";

/// K8: a word per script (the camellia, where the language has one), for a
/// family without Latin. Order does not matter; the family's first script
/// (in the server's order) picks the word.
const SCRIPT_SAMPLES: &[(&str, &str)] = &[
    ("Greek", "Καμέλια"),
    ("Cyrillic", "Камелия"),
    ("Armenian", "Կամելիա"),
    ("Georgian", "კამელია"),
    ("Hebrew", "קמליה"),
    ("Arabic", "كاميليا"),
    ("Devanagari", "कैमेलिया"),
    ("Bengali", "ক্যামেলিয়া"),
    ("Gujarati", "કેમેલિયા"),
    ("Tamil", "கமேலியா"),
    ("Telugu", "కామెల్లియా"),
    ("Kannada", "ಕ್ಯಾಮೆಲಿಯಾ"),
    ("Malayalam", "കാമെലിയ"),
    ("Sinhala", "කැමේලියා"),
    ("Thai", "คาเมลเลีย"),
    ("Lao", "ຄາເມລຍ"),
    ("Khmer", "កាមេលីយ៉ា"),
    ("Myanmar", "ကမ်မီလီယာ"),
    ("Ethiopic", "ካሜሊያ"),
    ("Chinese", "山茶花"),
    ("Japanese", "ツバキ"),
    ("Korean", "동백꽃"),
    ("Emoji", "🌺😀🎉"),
];

/// K8: what a family's row previews: the server's sample if it gave one,
/// [`LATIN_SAMPLE`] for a Latin (or unknown) family, else a word in its first
/// script.
pub fn preview(f: &Family) -> &str {
    if let Some(sample) = &f.sample {
        return sample;
    }
    if f.scripts.is_empty() || f.scripts.iter().any(|s| s == "Latin") {
        return LATIN_SAMPLE;
    }
    f.scripts
        .iter()
        .find_map(|s| SCRIPT_SAMPLES.iter().find(|(name, _)| name == s).map(|(_, word)| *word))
        .unwrap_or(LATIN_SAMPLE)
}

/// K7b: one row per family group, in the server's order.
pub fn families_from_groups(groups: Vec<fidl_camellia_fonts::FamilyGroup>) -> Vec<Family> {
    groups
        .into_iter()
        .filter_map(|g| {
            let name = g.name?;
            Some(Family {
                monospace: g.generic == Some(fidl_fuchsia_fonts::GenericFontFamily::Monospace),
                font_name: Box::leak(name.clone().into_boxed_str()),
                name,
                scripts: g.scripts.unwrap_or_default(),
                default_star: g.starred.unwrap_or(false),
                sample: g.sample,
                weights: g.weights.unwrap_or_default(),
            })
        })
        .collect()
}

/// K7b: the stars the page shows -- the user's when they have starred
/// anything, else the catalog's defaults, so a fresh device is not empty.
pub fn effective_starred(user: &[String], families: &[Family]) -> Vec<String> {
    if user.is_empty() {
        families.iter().filter(|f| f.default_star).map(|f| f.name.clone()).collect()
    } else {
        user.to_vec()
    }
}

/// Families from the listing, de-duplicated, **in the server's order** --
/// which is starred-first from the font catalog.
pub fn families_from(faces: &[camellia_fonts::ListedFace]) -> Vec<Family> {
    let mut out: Vec<Family> = Vec::new();
    for face in faces {
        let mono = face.generic == Some(fidl_fuchsia_fonts::GenericFontFamily::Monospace);
        let upright = face.slant == fidl_fuchsia_fonts::Slant::Upright;
        match out.iter_mut().find(|f| f.name == face.family) {
            Some(f) => {
                f.monospace |= mono;
                if upright && !f.weights.contains(&face.weight) {
                    f.weights.push(face.weight);
                    f.weights.sort_unstable();
                }
            }
            None => out.push(Family {
                name: face.family.clone(),
                monospace: mono,
                font_name: Box::leak(face.family.clone().into_boxed_str()),
                scripts: Vec::new(),
                default_star: false,
                sample: None,
                weights: if upright { vec![face.weight] } else { Vec::new() },
            }),
        }
    }
    out
}

/// The page's two groups. `starred` is [`effective_starred`]'s list: the stars
/// come first in that order and `rest` is alphabetical. With no stars at all,
/// `rest` is the server's order. `mono_first` (the monospace chooser) puts monospaced
/// families ahead of the rest inside each group.
pub fn listing<'a>(
    families: &'a [Family],
    starred: &[String],
    mono_first: bool,
) -> (Vec<&'a Family>, Vec<&'a Family>) {
    let mut stars: Vec<&Family> =
        starred.iter().filter_map(|s| families.iter().find(|f| &f.name == s)).collect();
    let mut rest: Vec<&Family> = families.iter().filter(|f| !starred.contains(&f.name)).collect();
    if !starred.is_empty() {
        rest.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    }
    if mono_first {
        // Stable, so each group keeps its order otherwise.
        stars.sort_by_key(|f| !f.monospace);
        rest.sort_by_key(|f| !f.monospace);
    }
    (stars, rest)
}

/// Star or unstar `name`: appended when added, removed when present.
pub fn toggle_star(starred: &[String], name: &str) -> Vec<String> {
    if starred.iter().any(|s| s == name) {
        starred.iter().filter(|s| *s != name).cloned().collect()
    } else {
        let mut out = starred.to_vec();
        out.push(name.to_string());
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fidl_fuchsia_fonts as fonts;

    fn face(family: &str, mono: bool) -> camellia_fonts::ListedFace {
        camellia_fonts::ListedFace {
            asset_id: 0,
            font_index: 0,
            family: family.into(),
            slant: fonts::Slant::Upright,
            weight: 400,
            width: 5,
            generic: mono.then_some(fonts::GenericFontFamily::Monospace),
        }
    }

    fn names(fs: &[&Family]) -> Vec<String> {
        fs.iter().map(|f| f.name.clone()).collect()
    }

    fn sample() -> Vec<Family> {
        families_from(&[
            face("Roboto", false),
            face("Roboto", false),
            face("Noto Sans", false),
            face("Roboto Mono", true),
            face("Arimo", false),
            face("Cousine", true),
        ])
    }

    #[test]
    fn families_dedupe_and_keep_the_servers_order() {
        let fs = sample();
        let order: Vec<&str> = fs.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(order, ["Roboto", "Noto Sans", "Roboto Mono", "Arimo", "Cousine"]);
        assert!(fs[2].monospace && !fs[0].monospace);
        assert_eq!(fs[0].font_name, "Roboto");
    }

    #[test]
    fn without_stars_the_servers_order_is_the_list() {
        let fs = sample();
        let (stars, rest) = listing(&fs, &[], false);
        assert!(stars.is_empty());
        assert_eq!(names(&rest), ["Roboto", "Noto Sans", "Roboto Mono", "Arimo", "Cousine"]);
    }

    #[test]
    fn stars_come_first_in_the_users_order_then_the_rest_alphabetically() {
        let fs = sample();
        let starred = vec!["Noto Sans".to_string(), "Gone".to_string(), "Cousine".to_string()];
        let (stars, rest) = listing(&fs, &starred, false);
        assert_eq!(
            names(&stars),
            ["Noto Sans", "Cousine"],
            "a star for a missing family is skipped"
        );
        assert_eq!(names(&rest), ["Arimo", "Roboto", "Roboto Mono"]);
    }

    #[test]
    fn the_monospace_chooser_puts_monospaced_families_first_in_each_group() {
        let fs = sample();
        let (stars, rest) = listing(&fs, &["Noto Sans".into(), "Cousine".into()], true);
        assert_eq!(names(&stars), ["Cousine", "Noto Sans"]);
        assert_eq!(names(&rest), ["Roboto Mono", "Arimo", "Roboto"]);
    }

    #[test]
    fn toggling_a_star_adds_at_the_end_and_removes_in_place() {
        let s = toggle_star(&[], "A");
        let s = toggle_star(&s, "B");
        assert_eq!(s, ["A", "B"]);
        assert_eq!(toggle_star(&s, "A"), ["B"]);
    }

    fn family(name: &str, default_star: bool) -> Family {
        Family {
            name: name.into(),
            monospace: false,
            font_name: Box::leak(name.to_string().into_boxed_str()),
            scripts: Vec::new(),
            default_star,
            sample: None,
            weights: Vec::new(),
        }
    }

    /// C24: a family is asked for a weight it has: the wanted one, else
    /// Regular, else the nearest.
    #[test]
    fn a_weight_is_picked_from_what_the_family_has() {
        assert_eq!(pick_weight(500, &[100, 300, 400, 500, 700]), 500);
        assert_eq!(pick_weight(500, &[400, 700]), 400);
        assert_eq!(pick_weight(500, &[300, 600]), 600);
        assert_eq!(pick_weight(500, &[]), 500);
        assert_eq!(weight_name(500), "Medium");
        assert_eq!(weight_name(550), "550");
    }

    /// K8: emoji and icon fonts preview their own text; a non-Latin font
    /// previews a word in its script; everything else the Latin sample.
    #[test]
    fn previews_follow_the_server_sample_then_the_scripts() {
        let mut f = family("Noto Color Emoji", false);
        f.sample = Some("😀".into());
        assert_eq!(preview(&f), "😀");
        let mut korean = family("Some Korean", false);
        korean.scripts = vec!["Korean".into()];
        assert_eq!(preview(&korean), "동백꽃");
        let mut plex = family("IBM Plex Sans", true);
        plex.scripts = vec!["Latin".into(), "Arabic".into()];
        assert_eq!(preview(&plex), LATIN_SAMPLE);
        assert_eq!(preview(&family("Unknown", false)), LATIN_SAMPLE);
    }

    /// K7b: a fresh device shows the catalog's stars; once the user stars
    /// anything, their list is the truth, and the first toggle starts from
    /// the defaults rather than dropping them.
    #[test]
    fn defaults_are_shown_until_the_user_stars_and_the_first_toggle_keeps_them() {
        let fs = [family("IBM Plex Sans", true), family("Lato", false), family("Noto Sans", true)];
        assert_eq!(effective_starred(&[], &fs), ["IBM Plex Sans", "Noto Sans"]);
        let after = toggle_star(&effective_starred(&[], &fs), "Lato");
        assert_eq!(after, ["IBM Plex Sans", "Noto Sans", "Lato"]);
        assert_eq!(effective_starred(&after, &fs), after);
        let unstar = toggle_star(&effective_starred(&[], &fs), "Noto Sans");
        assert_eq!(unstar, ["IBM Plex Sans"]);
    }

    #[test]
    fn groups_become_families_with_scripts_and_default_stars() {
        let groups = vec![fidl_camellia_fonts::FamilyGroup {
            name: Some("JetBrains Mono".into()),
            members: Some(vec!["JetBrains Mono".into()]),
            scripts: Some(vec!["Latin".into(), "Greek".into()]),
            generic: Some(fidl_fuchsia_fonts::GenericFontFamily::Monospace),
            starred: Some(true),
            installed: Some(false),
            ..Default::default()
        }];
        let fs = families_from_groups(groups);
        assert_eq!(fs.len(), 1);
        assert!(fs[0].monospace && fs[0].default_star);
        assert_eq!(fs[0].scripts, ["Latin", "Greek"]);
    }
}
