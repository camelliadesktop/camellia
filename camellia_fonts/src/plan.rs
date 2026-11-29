// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! The font plan: *what* Camellia asks `fuchsia.fonts.Provider` for.
//!
//! Pure data plus a pure mapping onto `fuchsia.fonts/TypefaceRequest`; no FIDL
//! calls, no Zircon objects, so it is exercised directly by the unit tests.

use fidl_fuchsia_fonts as fonts;

/// A representative Han ideograph (U+4E2D, "middle").
///
/// Used as a `code_points` probe so the server has to answer with a face whose
/// character set covers CJK — i.e. Noto Sans CJK — rather than with the Latin
/// default. We ask by code point instead of by family name so the *server's*
/// fallback configuration stays the source of truth.
pub const CJK_PROBE: u32 = 0x4E2D;

/// A representative emoji (U+1F600, "grinning face").
///
/// Same trick as [`CJK_PROBE`], aimed at Noto Color Emoji.
pub const EMOJI_PROBE: u32 = 0x1F600;

/// One entry in a [`FontPlan`]: a single `GetTypeface` call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FamilySpec {
    /// Human-readable name for logs and `LoadedFace::label`.
    pub label: String,
    /// Desired family name, if any. `None` leaves the choice entirely to the
    /// server's fallback chain, which is what the CJK and emoji probes want.
    pub family: Option<String>,
    /// Code points the returned face must cover.
    pub code_points: Vec<u32>,
    /// Generic family to fall back to when `family` is absent or does not
    /// cover `code_points`.
    pub fallback_family: Option<fonts::GenericFontFamily>,
    /// Desired weight, if the entry wants a specific one.
    ///
    /// `None` leaves it unset, which the FIDL defines as `WEIGHT_NORMAL`. A
    /// text stack that never asks for a weight gets a database of **regular
    /// faces only**, and neither cosmic-text nor swash synthesises a bold — a
    /// `Weight::BOLD` shaping request simply falls back to regular and renders
    /// visibly thinner than a toolkit that loaded a real bold face.
    pub weight: Option<u16>,
}

impl FamilySpec {
    /// Builds the `TypefaceRequest` for this entry.
    ///
    /// `flags` is deliberately empty: neither `EXACT_FAMILY` nor `EXACT_STYLE`
    /// is set, so the server performs family fallback on our behalf. The cache
    /// miss policy is left unset, which the FIDL defines as
    /// `BLOCK_UNTIL_DOWNLOADED` — correct here because this runs once during
    /// start-up, before the first frame, and a missing face would flash tofu.
    pub fn to_request(&self) -> fonts::TypefaceRequest {
        fonts::TypefaceRequest {
            query: Some(fonts::TypefaceQuery {
                family: self.family.as_ref().map(|name| fonts::FamilyName { name: name.clone() }),
                code_points: if self.code_points.is_empty() {
                    None
                } else {
                    Some(self.code_points.clone())
                },
                fallback_family: self.fallback_family,
                style: self
                    .weight
                    .map(|weight| fonts::Style2 { weight: Some(weight), ..Default::default() }),
                ..Default::default()
            }),
            flags: Some(fonts::TypefaceRequestFlags::empty()),
            ..Default::default()
        }
    }
}

/// The set of typefaces a Camellia process wants at start-up.
///
/// Kept as a plain struct so G3's theming pipeline can derive one from a
/// `FontConfig` without touching the fetch path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FontPlan {
    /// Entries, fetched in order.
    pub families: Vec<FamilySpec>,
}

impl FamilySpec {
    /// Roboto, the platform's Latin sans-serif.
    fn sans() -> Self {
        Self {
            label: "sans-serif".to_string(),
            family: Some("Roboto".to_string()),
            code_points: Vec::new(),
            fallback_family: Some(fonts::GenericFontFamily::SansSerif),
            weight: None,
        }
    }

    /// Roboto **Bold**, the same family at weight 700.
    ///
    /// A separate entry because `GetTypeface` answers one face per request:
    /// asking for "Roboto" gets the regular face and nothing else, so a stack
    /// that wants bold text has to ask for bold text. Without this the WM's
    /// `fontdb` holds only regular faces and every bold shaping request
    /// silently falls back — which is exactly what made an SSD titlebar render
    /// visibly thinner than the CSD header bar beside it.
    fn sans_bold() -> Self {
        Self {
            label: "sans-serif-bold".to_string(),
            family: Some("Roboto".to_string()),
            code_points: Vec::new(),
            fallback_family: Some(fonts::GenericFontFamily::SansSerif),
            weight: Some(fonts::WEIGHT_BOLD),
        }
    }

    /// Roboto Mono, the platform's Latin fixed-pitch face. Note that Fuchsia
    /// ships no Latin "Noto Sans Mono" -- that name exists only inside the CJK
    /// collection -- so this is the family to point a monospace default at.
    fn mono() -> Self {
        Self {
            label: "monospace".to_string(),
            family: Some("Roboto Mono".to_string()),
            code_points: Vec::new(),
            fallback_family: Some(fonts::GenericFontFamily::Monospace),
            weight: None,
        }
    }

    /// Asked for by code point, so the server's fallback chain selects the
    /// face (Noto Sans CJK) instead of us hardcoding a family name.
    fn cjk() -> Self {
        Self {
            label: "cjk".to_string(),
            family: None,
            code_points: vec![CJK_PROBE],
            fallback_family: Some(fonts::GenericFontFamily::SansSerif),
            weight: None,
        }
    }

    /// Likewise for emoji (Noto Color Emoji).
    fn emoji() -> Self {
        Self {
            label: "emoji".to_string(),
            family: None,
            code_points: vec![EMOJI_PROBE],
            fallback_family: Some(fonts::GenericFontFamily::Emoji),
            weight: None,
        }
    }
}

impl FontPlan {
    /// The fixed v1 plan: a Latin sans-serif, a Latin monospace, a CJK face,
    /// and an emoji face.
    ///
    /// Four round-trips. Everything else common scripts need is reached
    /// through cosmic-text's own fallback once these are in the database, and
    /// the small embedded Latin + icon fonts remain the always-available
    /// floor underneath.
    ///
    /// Deliberately *not* the whole open-fonts collection: the provider has no
    /// enumeration method, and registering every face would cost every process
    /// a large `fontdb` parse at every launch for faces almost none of them
    /// draw. Per-app font choice belongs to G3's theming pipeline, which is why
    /// [`FontPlan`] is plain data — see the design doc's "Which fonts can an
    /// app use?" section.
    pub fn v1() -> Self {
        Self {
            families: vec![
                FamilySpec::sans(),
                FamilySpec::sans_bold(),
                FamilySpec::mono(),
                FamilySpec::cjk(),
                FamilySpec::emoji(),
            ],
        }
    }

    /// The window manager's plan (ROADMAP_WM K2b): sans + CJK + emoji.
    ///
    /// Titlebars are UI chrome, never fixed-pitch text, so the monospace face
    /// `v1` fetches for applications is omitted — it would be ~123 KiB and a
    /// round-trip the WM never draws with. Everything else is identical, so
    /// the faces are the same blobs the apps map and cost the WM no private
    /// memory.
    pub fn chrome() -> Self {
        Self {
            families: vec![
                FamilySpec::sans(),
                FamilySpec::sans_bold(),
                FamilySpec::cjk(),
                FamilySpec::emoji(),
            ],
        }
    }
}

impl Default for FontPlan {
    fn default() -> Self {
        Self::v1()
    }
}

/// Checks that a fetched face is the family the plan asked for.
///
/// `GetTypeface` answers a *query*, not a demand: the server is free to satisfy
/// `family: "Roboto Mono"` with some other face from the `Monospace` generic
/// family, and the response carries no family name, so nothing in the fetch
/// path can notice. The families a face registers under are only visible once
/// something parses the file — which `camellia_fonts` deliberately cannot do
/// (no `fontdb` dependency; that is what keeps this crate usable from the raw
/// Flatland compositor). So the check is a pure function over names, and the
/// caller — which has just registered the face and therefore has the list —
/// supplies `registered`.
///
/// Returns `None` when the plan entry asked for no particular family (the CJK
/// and emoji probes), or when `requested` appears in `registered`. Otherwise
/// returns a description of the mismatch, for the caller to log.
///
/// Matching is case-insensitive: family names come from the font's `name`
/// table and their capitalisation is not guaranteed to match a query.
pub fn verify_family(spec: &FamilySpec, registered: &[String]) -> Option<String> {
    let requested = spec.family.as_ref()?;
    if registered.iter().any(|got| got.eq_ignore_ascii_case(requested)) {
        return None;
    }
    Some(format!(
        "plan entry '{}' asked for family \"{}\" but the provider returned {}",
        spec.label,
        requested,
        if registered.is_empty() {
            "a file registering no families".to_string()
        } else {
            format!("\"{}\"", registered.join("\", \""))
        }
    ))
}

/// Maps a plan onto the FIDL requests that realise it, in order.
pub fn plan_requests(plan: &FontPlan) -> Vec<fonts::TypefaceRequest> {
    plan.families.iter().map(FamilySpec::to_request).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn query(request: &fonts::TypefaceRequest) -> &fonts::TypefaceQuery {
        request.query.as_ref().expect("every planned request carries a query")
    }

    #[fuchsia::test]
    fn v1_plan_is_sans_mono_cjk_emoji() {
        let plan = FontPlan::default();
        let labels: Vec<&str> = plan.families.iter().map(|spec| spec.label.as_str()).collect();
        assert_eq!(labels, vec!["sans-serif", "sans-serif-bold", "monospace", "cjk", "emoji"]);
    }

    #[fuchsia::test]
    fn chrome_plan_is_sans_cjk_emoji() {
        // The WM draws titlebars, never fixed-pitch text, so it deliberately
        // skips the monospace face the apps fetch. It does *not* skip the bold
        // sans: titlebar text is bold, and nothing in the stack synthesises a
        // bold from a regular face, so a regular-only database renders it
        // silently thinner.
        let plan = FontPlan::chrome();
        let labels: Vec<&str> = plan.families.iter().map(|spec| spec.label.as_str()).collect();
        assert_eq!(labels, vec!["sans-serif", "sans-serif-bold", "cjk", "emoji"]);
    }

    /// The bold entry differs from the regular one in exactly one field, and
    /// carries a real weight into the query. Asking for a family without a
    /// weight gets the regular face and nothing else -- `GetTypeface` answers
    /// one face per request.
    #[fuchsia::test]
    fn sans_bold_asks_for_weight_700_and_nothing_else_differs() {
        let regular = FamilySpec::sans();
        let bold = FamilySpec::sans_bold();
        assert_eq!(regular.weight, None);
        assert_eq!(bold.weight, Some(fonts::WEIGHT_BOLD));
        assert_eq!(bold.family, regular.family);
        assert_eq!(bold.fallback_family, regular.fallback_family);
        assert_ne!(bold.label, regular.label);

        let bold_request = bold.to_request();
        let regular_request = regular.to_request();
        assert_eq!(
            query(&bold_request).style.as_ref().and_then(|s| s.weight),
            Some(fonts::WEIGHT_BOLD)
        );
        assert_eq!(query(&regular_request).style, None);
    }

    #[fuchsia::test]
    fn chrome_and_app_plans_share_their_family_specs() {
        // The two plans must not drift: an entry present in both has to be
        // byte-identical, or the WM and the apps would ask for different faces
        // and stop sharing blobs.
        let app = FontPlan::v1();
        let chrome = FontPlan::chrome();
        for spec in &chrome.families {
            let twin = app
                .families
                .iter()
                .find(|s| s.label == spec.label)
                .expect("every chrome entry also appears in the app plan");
            assert_eq!(twin, spec);
        }
    }

    #[fuchsia::test]
    fn requests_carry_family_code_points_and_flags() {
        let requests = plan_requests(&FontPlan::default());
        assert_eq!(requests.len(), 5);

        // The three Latin faces are requested by name, with no code point
        // constraint. Regular and bold are the same family at two weights --
        // `GetTypeface` answers one face per request, so bold has to be asked
        // for separately or the database holds regular faces only.
        let sans = query(&requests[0]);
        assert_eq!(sans.family.as_ref().map(|f| f.name.as_str()), Some("Roboto"));
        assert_eq!(sans.code_points, None);
        assert_eq!(sans.fallback_family, Some(fonts::GenericFontFamily::SansSerif));

        let sans_bold = query(&requests[1]);
        assert_eq!(sans_bold.family.as_ref().map(|f| f.name.as_str()), Some("Roboto"));
        assert_eq!(sans_bold.style.as_ref().and_then(|s| s.weight), Some(fonts::WEIGHT_BOLD));

        let mono = query(&requests[2]);
        assert_eq!(mono.family.as_ref().map(|f| f.name.as_str()), Some("Roboto Mono"));
        assert_eq!(mono.code_points, None);
        assert_eq!(mono.fallback_family, Some(fonts::GenericFontFamily::Monospace));

        // CJK and emoji are requested by code point only, so the server's own
        // fallback configuration picks the face.
        let cjk = query(&requests[3]);
        assert_eq!(cjk.family, None);
        assert_eq!(cjk.code_points.as_deref(), Some(&[CJK_PROBE][..]));
        assert_eq!(cjk.fallback_family, Some(fonts::GenericFontFamily::SansSerif));

        let emoji = query(&requests[4]);
        assert_eq!(emoji.family, None);
        assert_eq!(emoji.code_points.as_deref(), Some(&[EMOJI_PROBE][..]));
        assert_eq!(emoji.fallback_family, Some(fonts::GenericFontFamily::Emoji));

        // Fallback must stay enabled on every request: EXACT_FAMILY would
        // defeat the whole point of asking the server to resolve CJK/emoji.
        for request in &requests {
            assert_eq!(request.flags, Some(fonts::TypefaceRequestFlags::empty()));
            assert!(!request.flags.unwrap().contains(fonts::TypefaceRequestFlags::EXACT_FAMILY));
        }
    }

    #[fuchsia::test]
    fn verify_family_accepts_the_requested_family() {
        let spec = FamilySpec::mono();
        assert_eq!(verify_family(&spec, &["Roboto Mono".to_string()]), None);
        // Case-insensitive: the name comes from the font's own `name` table.
        assert_eq!(verify_family(&spec, &["ROBOTO MONO".to_string()]), None);
        // A collection registers several families; one match is enough.
        assert_eq!(
            verify_family(&spec, &["Roboto Mono".to_string(), "Roboto Mono Light".to_string()]),
            None
        );
    }

    #[fuchsia::test]
    fn verify_family_reports_a_substituted_face() {
        // The case this exists for: the server honours the Monospace fallback
        // with some other mono face, and the fetch path cannot tell.
        let spec = FamilySpec::mono();
        let warning = verify_family(&spec, &["Noto Sans Mono".to_string()])
            .expect("a substituted family must be reported");
        assert!(warning.contains("monospace"), "{warning}");
        assert!(warning.contains("Roboto Mono"), "{warning}");
        assert!(warning.contains("Noto Sans Mono"), "{warning}");

        let empty = verify_family(&spec, &[]).expect("no families is also a mismatch");
        assert!(empty.contains("no families"), "{empty}");
    }

    #[fuchsia::test]
    fn verify_family_is_silent_for_code_point_probes() {
        // The CJK and emoji entries name no family on purpose -- the server's
        // fallback chain is meant to choose -- so there is nothing to verify.
        assert_eq!(verify_family(&FamilySpec::cjk(), &["Noto Sans CJK SC".to_string()]), None);
        assert_eq!(verify_family(&FamilySpec::emoji(), &[]), None);
    }

    #[fuchsia::test]
    fn custom_plans_round_trip_through_plan_requests() {
        let plan = FontPlan {
            families: vec![FamilySpec {
                label: "serif".to_string(),
                family: Some("Roboto Slab".to_string()),
                code_points: vec![0x41, 0x42],
                fallback_family: Some(fonts::GenericFontFamily::Serif),
                weight: None,
            }],
        };
        let requests = plan_requests(&plan);
        assert_eq!(requests.len(), 1);
        let q = query(&requests[0]);
        assert_eq!(q.family.as_ref().map(|f| f.name.as_str()), Some("Roboto Slab"));
        assert_eq!(q.code_points.as_deref(), Some(&[0x41, 0x42][..]));
        assert_eq!(q.fallback_family, Some(fonts::GenericFontFamily::Serif));
    }
}
