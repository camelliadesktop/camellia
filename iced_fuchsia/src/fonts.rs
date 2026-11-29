// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! System fonts for iced apps (ROADMAP_WM K2).
//!
//! The mirror image of `winit_fuchsia_runtime::fonts`: both render paths
//! shape through the same process-global `iced_graphics` font system, so
//! both fetch the same plan through the same shared [`camellia_fonts`]
//! client and register the result the same way. See that module for the
//! reasoning; the only difference is the load point, which here is
//! `run_program` setup, before the first `UserInterface` is built.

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
                let faces = camellia_fonts::install(font_system.raw().db_mut(), &library).faces();
                log::info!(
                    "camellia fonts: {faces} face(s) in {} file(s) registered lazily",
                    library.files.len()
                );
                camellia_fonts::record_inspect(inspect_root, "library", library.stats);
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
