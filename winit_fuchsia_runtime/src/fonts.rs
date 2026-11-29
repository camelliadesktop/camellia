// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! System fonts for libcosmic apps (ROADMAP_WM K2).
//!
//! Fetches Roboto + Noto Sans CJK + Noto Color Emoji from
//! `fuchsia.fonts.Provider` via the shared [`camellia_fonts`] client and
//! registers them with the process-global font database that
//! iced/libcosmic shape against, so CJK and emoji render instead of tofu
//! without any Camellia binary embedding a 19 MiB typeface.
//!
//! **Ordering matters.** This must complete before `cosmic::app::run`
//! performs its first layout — a frame drawn before the faces land would
//! flash tofu, and cosmic-text caches its font matches. `bootstrap()`
//! satisfies that: the runtime loads fonts on the worker thread before it
//! signals the bootstrap oneshot, and the app's main thread is blocked on
//! that oneshot until then.

use iced_graphics::text::cosmic_text::fontdb;

/// Installs the system fonts into the global font database.
///
/// K4b: the whole collection, when `camellia_font_server` lists it -- every
/// face registered without parsing, each file mapped the first time
/// cosmic-text reads it. Otherwise K2's fixed plan through
/// `fuchsia.fonts.Provider`. Degrades to a warning and a no-op if neither is
/// reachable, leaving the embedded Latin floor in place.
pub async fn load_system_fonts() {
    let inspect_root = fuchsia_inspect::component::inspector().root();
    if let Some(library) = camellia_fonts::connect_library().await {
        match iced_graphics::text::font_system().write() {
            Ok(mut font_system) => {
                let registered = camellia_fonts::install(font_system.raw().db_mut(), &library);
                log::info!(
                    "camellia fonts: {} face(s) in {} file(s) registered lazily",
                    registered.faces(),
                    library.files.len()
                );
                camellia_fonts::record_inspect(inspect_root, "library", library.stats.clone());
                // K4d: follow installs and removals for the life of the app.
                crate::scope::feeds().spawn_local(follow_font_set(registered, library.stats));
            }
            Err(e) => {
                log::warn!("camellia fonts: global font system poisoned ({e:?}); skipping load")
            }
        }
        return;
    }

    let plan = camellia_fonts::FontPlan::default();
    let faces = camellia_fonts::connect_and_fetch(&plan).await;
    let stats = std::sync::Arc::new(camellia_fonts::LibraryStats::default());
    stats.files.store(faces.len(), std::sync::atomic::Ordering::Relaxed);
    camellia_fonts::record_inspect(
        inspect_root,
        if faces.is_empty() { "none" } else { "plan" },
        stats,
    );
    if faces.is_empty() {
        return;
    }

    // `raw()` hands back the underlying cosmic-text `FontSystem` so the
    // bytes can go in as a shared `Arc` instead of through
    // `FontSystem::load_font`, which takes a `Cow<'static, [u8]>` and would
    // force a second copy of every face. Registering a `.ttc` collection
    // registers every face inside it, which is how the per-language
    // "Noto Sans CJK SC" / "... JP" families cosmic-text's fallback list
    // asks for by name become resolvable from one buffer.
    let mut font_system = match iced_graphics::text::font_system().write() {
        Ok(font_system) => font_system,
        Err(e) => {
            log::warn!("camellia fonts: global font system poisoned ({e:?}); skipping load");
            return;
        }
    };
    let db = font_system.raw().db_mut();
    for face in &faces {
        let ids = db.load_font_source(fontdb::Source::Binary(face.data.clone()));
        // Report the families the file actually registered under. `GetTypeface`
        // answers a query, not a demand -- the server may satisfy
        // `family: "Roboto Mono"` from the Monospace fallback with some other
        // face, and the response carries no family name, so this is the only
        // place the substitution becomes visible.
        let registered = registered_families(db, &ids);
        log::info!(
            "camellia fonts: '{}' -> [{}] ({} face(s))",
            face.label,
            registered.join(", "),
            ids.len()
        );
        if let Some(mismatch) =
            camellia_fonts::verify_family(&plan_spec(&plan, &face.label), &registered)
        {
            log::warn!("camellia fonts: {mismatch}");
        }
    }
    log::info!("camellia fonts: {} typeface file(s) registered with cosmic-text", faces.len());
}

/// Family names a just-registered source landed under, deduplicated and in
/// registration order. A `.ttc` contributes one entry per face it contains.
fn registered_families(db: &fontdb::Database, ids: &[fontdb::ID]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for id in ids {
        let Some(info) = db.face(*id) else { continue };
        for (name, _lang) in &info.families {
            if !out.iter().any(|seen| seen == name) {
                out.push(name.clone());
            }
        }
    }
    out
}

/// K4d: apply every font-set change to the global font system, then make the
/// application run `view()` again.
///
/// Two steps do the second half. Bumping iced's `FontSystem` version makes
/// every cached paragraph re-shape on its next layout (`paragraph.rs` compares
/// versions) -- registering faces through `raw()` does not bump it, by design
/// (K2 §8.4). And re-sending the current theme through the theme subscription
/// is what makes the application *have* a next layout, with no new plumbing.
async fn follow_font_set(
    registered: camellia_fonts::Registered,
    stats: std::sync::Arc<camellia_fonts::LibraryStats>,
) {
    let registered = std::cell::RefCell::new(registered);
    camellia_fonts::watch_font_set(|change| {
        let (registered, stats) = (&registered, stats.clone());
        async move {
            let Some(library) = camellia_fonts::refetch_library(stats).await else { return };
            match iced_graphics::text::font_system().write() {
                Ok(mut font_system) => {
                    let (added, removed) = camellia_fonts::apply_change(
                        font_system.raw().db_mut(),
                        &mut registered.borrow_mut(),
                        &library,
                        change,
                    );
                    font_system.bump_version();
                    log::info!("camellia fonts: font set changed: +{added} -{removed} face(s)");
                }
                Err(e) => {
                    log::warn!(
                        "camellia fonts: global font system poisoned ({e:?}); change ignored"
                    );
                    return;
                }
            }
            crate::theme::poke();
        }
    })
    .await;
}

/// The plan entry a `LoadedFace` came from, matched back by label.
fn plan_spec(plan: &camellia_fonts::FontPlan, label: &str) -> camellia_fonts::FamilySpec {
    plan.families.iter().find(|spec| spec.label == label).cloned().unwrap_or_else(|| {
        camellia_fonts::FamilySpec {
            label: label.to_string(),
            family: None,
            code_points: Vec::new(),
            fallback_family: None,
            weight: None,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use camellia_fonts::{FamilySpec, FontPlan};

    /// Roboto Mono is what `FontPlan::v1()`'s "monospace" entry asks the
    /// provider for. Noto Sans Mono is what libcosmic embeds and what
    /// `cosmic::font::mono()` names by default. Both are shipped into the test
    /// package by the `test_fonts` resource in BUILD.gn.
    const ROBOTO_MONO: &str = "/pkg/data/test_fonts/RobotoMono-Regular.ttf";
    const NOTO_SANS_MONO: &str = "/pkg/data/test_fonts/NotoSansMono-Regular.ttf";

    fn load(db: &mut fontdb::Database, path: &str) -> Vec<fontdb::ID> {
        let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("packaged {path}: {e:?}"));
        db.load_font_source(fontdb::Source::Binary(std::sync::Arc::new(bytes))).to_vec()
    }

    fn family_of(db: &fontdb::Database, id: fontdb::ID) -> String {
        db.face(id).expect("face info").families[0].0.clone()
    }

    fn resolve(db: &fontdb::Database, name: &str) -> Option<fontdb::ID> {
        db.query(&fontdb::Query { families: &[fontdb::Family::Name(name)], ..Default::default() })
    }

    /// The plan's monospace entry names "Roboto Mono", and the file the
    /// platform serves for it must actually register under that family --
    /// otherwise `Font::with_name("Roboto Mono")` in an app silently gets
    /// something else.
    #[fuchsia::test]
    fn roboto_mono_registers_under_the_name_the_plan_requests() {
        let mut db = fontdb::Database::new();
        let ids = load(&mut db, ROBOTO_MONO);
        assert_eq!(ids.len(), 1);

        let families = registered_families(&db, &ids);
        assert_eq!(families, vec!["Roboto Mono".to_string()]);
        assert!(db.face(ids[0]).expect("face info").monospaced);

        // And the plan's own check agrees.
        let spec = plan_spec(&FontPlan::v1(), "monospace");
        assert_eq!(spec.family.as_deref(), Some("Roboto Mono"));
        assert_eq!(camellia_fonts::verify_family(&spec, &families), None);
    }

    /// The question this test exists to settle: with **both** mono faces in one
    /// database -- which is exactly the state of a libcosmic app after K2, since
    /// libcosmic embeds Noto Sans Mono and K2 fetches Roboto Mono -- the two
    /// names must resolve to two *different* faces. If they collapsed to one,
    /// the gallery's `Font::with_name("Roboto Mono")` lines and its
    /// `cosmic::font::mono()` line would be the same face, and the visual
    /// probe would be meaningless.
    #[fuchsia::test]
    fn roboto_mono_and_noto_sans_mono_resolve_to_distinct_faces() {
        let mut db = fontdb::Database::new();
        let roboto = load(&mut db, ROBOTO_MONO);
        let noto = load(&mut db, NOTO_SANS_MONO);

        let by_roboto = resolve(&db, "Roboto Mono").expect("Roboto Mono resolves");
        let by_noto = resolve(&db, "Noto Sans Mono").expect("Noto Sans Mono resolves");

        assert_ne!(by_roboto, by_noto, "the two mono families must not collapse");
        assert_eq!(by_roboto, roboto[0]);
        assert_eq!(by_noto, noto[0]);
        assert_eq!(family_of(&db, by_roboto), "Roboto Mono");
        assert_eq!(family_of(&db, by_noto), "Noto Sans Mono");
    }

    /// fontdb does no implicit fallback: an unknown family resolves to nothing.
    /// That is what makes the check above meaningful -- a name either matches a
    /// loaded face or it does not, and cosmic-text's fallback chain is a
    /// separate layer above.
    #[fuchsia::test]
    fn an_unloaded_family_does_not_resolve() {
        let mut db = fontdb::Database::new();
        let _ = load(&mut db, ROBOTO_MONO);
        assert!(resolve(&db, "Noto Sans Mono").is_none());
        assert!(resolve(&db, "Open Sans").is_none());
    }

    /// `registered_families` deduplicates and preserves order, so the log line
    /// stays readable for a `.ttc` with many faces per family.
    #[fuchsia::test]
    fn registered_families_dedups() {
        let mut db = fontdb::Database::new();
        let mut ids = load(&mut db, ROBOTO_MONO);
        ids.extend(load(&mut db, ROBOTO_MONO));
        assert_eq!(ids.len(), 2);
        assert_eq!(registered_families(&db, &ids), vec!["Roboto Mono".to_string()]);
    }

    /// `plan_spec` falls back to a family-less spec for an unknown label, so a
    /// renamed plan entry degrades to "no check" rather than a panic.
    #[fuchsia::test]
    fn plan_spec_is_total() {
        let spec = plan_spec(&FontPlan::v1(), "not-a-label");
        assert_eq!(spec.family, None);
        assert_eq!(camellia_fonts::verify_family(&spec, &[]), None);
        let _: FamilySpec = spec;
    }
}
