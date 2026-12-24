// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Shared `fuchsia.fonts.Provider` client for the Camellia shell (ROADMAP_WM K2).
//!
//! Fuchsia ships the open-fonts collection (Roboto, Noto Sans CJK, Noto Color
//! Emoji) behind `fuchsia.fonts.Provider`, so no Camellia binary has to embed
//! the multi-megabyte CJK/emoji faces. This crate is the one place that knows
//! how to ask for them:
//!
//! * [`FontPlan`] — *what* to fetch, as plain data (v1 is a fixed sans + CJK +
//!   emoji plan; G3's theme work can derive a plan from `FontConfig` later).
//! * [`plan_requests`] — the pure plan → `fuchsia.fonts/TypefaceRequest`
//!   mapping.
//! * [`FontCache`] — dedup by `buffer_id`, the identity key the FIDL itself
//!   guarantees (responses with equal `buffer_id` hold equal bytes).
//! * [`fetch_all`] / [`connect_and_fetch`] — the Fuchsia adapter, which reads
//!   each returned VMO once and hands back [`LoadedFace`]s.
//! * [`Library`] / [`connect_library`] / [`install`] (K4b) — the whole
//!   collection from `fuchsia.fonts.experimental.Provider`, registered with a
//!   `fontdb` without parsing and mapped lazily. The default since K4b; the
//!   plan above is its fallback when that protocol is not routed.
//!
//! Everything degrades rather than fails: an unreachable provider, a closed
//! channel, or a family the server cannot match produces a `WARN` and an empty
//! (or short) result, and the caller keeps rendering with its embedded Latin
//! floor. Nothing here panics and nothing here returns a fatal error.
//!
//! # Installing the result
//!
//! The plan path knows nothing about cosmic-text. The [`library`] path (K4b)
//! links **cosmic-text only** -- for `fontdb`, which every caller already
//! links, the WM included -- and never iced or libcosmic, so the WM (K2b)
//! still reuses it without a widget toolkit. Consumers on the plan path
//! install the faces into the process-global font system, **before** the first
//! layout:
//!
//! ```ignore
//! let faces = camellia_fonts::connect_and_fetch(&camellia_fonts::FontPlan::default()).await;
//! let mut fs = iced_graphics::text::font_system().write().unwrap();
//! let db = fs.raw().db_mut();
//! for face in &faces {
//!     db.load_font_source(cosmic_text::fontdb::Source::Binary(face.data.clone()));
//! }
//! ```
//!
//! Note that a `Source::Binary` of a TrueType *collection* (`.ttc`, which is
//! what Noto Sans CJK is) registers every face in the collection, so the
//! per-language families cosmic-text's fallback list asks for by name
//! ("Noto Sans CJK SC", "Noto Sans CJK JP", ...) all become resolvable from
//! the single buffer. `LoadedFace::font_index` is retained for consumers that
//! need to address one specific face inside the collection.

/// K6: Camellia's interface family -- what an unset `Fonts.interface` means
/// in the WM and in every libcosmic application.
pub const DEFAULT_INTERFACE_FAMILY: &str = "IBM Plex Sans";
/// C24, K11: the weight an unset `Fonts.interface` means: Regular, which stem
/// darkening keeps easy to read. The WM's SSD titles are Bold whatever this is.
pub const DEFAULT_INTERFACE_WEIGHT: u16 = 400;
/// K5: whether glyphs are hinted until a setting says otherwise: smooth,
/// unhinted text, the macOS look (operator, 2026-10-24).
pub const DEFAULT_HINTING: bool = false;
/// K11: whether smooth text gets stem darkening and the light text correction
/// until a setting says otherwise. The iced fork has a copy, for clients that
/// watch no settings (`iced_graphics::text`).
pub const DEFAULT_STEM_DARKENING: bool = true;
/// K7a: what an unset `Fonts.monospace` means (K6 had IBM Plex Mono).
pub const DEFAULT_MONOSPACE_FAMILY: &str = "JetBrains Mono";

pub mod cache;
pub mod companions;
pub mod fetch;
pub mod library;
pub mod plan;

pub use cache::{FontCache, FontData};
pub use companions::{CompanionFallback, companions_of};
pub use fetch::{connect_and_fetch, fetch_all};
pub use library::{
    FontSetChange, Library, LibraryStats, ListedFace, Registered, apply_change, apply_update,
    connect_library, fetch_library, install, record_inspect, refetch_library, watch_font_set,
};
pub use plan::{CJK_PROBE, EMOJI_PROBE, FamilySpec, FontPlan, plan_requests, verify_family};

use std::sync::Arc;

/// One typeface returned by `fuchsia.fonts.Provider`, ready to be registered
/// with a font database.
///
/// `data` is shared: two plan entries that the server answers with the same
/// `buffer_id` yield the same `Arc`, so a process holds exactly one copy of
/// each distinct font file (see [`FontCache`]).
#[derive(Debug, Clone)]
pub struct LoadedFace {
    /// The plan entry this face satisfied, for logs and diagnostics.
    pub label: String,
    /// The bytes of the digital font file (a `.ttf` or a `.ttc` collection).
    pub data: Arc<FontData>,
    /// Index of the matched typeface within `data`, for collections.
    pub font_index: u32,
    /// The provider's identity key for `data`.
    pub buffer_id: u32,
}
