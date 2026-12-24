// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! The window manager's font stack (ROADMAP_WM K2b).
//!
//! `camellia_wm` is a raw Flatland compositor — it embeds child viewports and
//! interposes input, which iced cannot host — so it does not get text by being
//! rewritten as a libcosmic app. Instead it links **cosmic-text only**
//! (shaping + rasterization, no widget framework) and populates it from the
//! same `fuchsia.fonts.Provider` faces the applications use, through the
//! shared `camellia_fonts` client.
//!
//! K2b ended at "a ready `FontSystem`"; C1 added the drawing, and **B6** adds
//! the caching, which is why this type is now the WM's whole text front door
//! rather than a font holder. [`ChromeFonts::shape_title`] and
//! [`ChromeFonts::raster_title`] are the pair callers want — between them they
//! hold both cache levels, so a titlebar that re-rasters for a reason
//! unrelated to its text does no shaping and no glyph rasterization at all.

use crate::render::title_cache::ShapedTitleCache;
use crate::render::title_text::{self, ShapedTitle, TitleStyle};
use cosmic_text::{FontSystem, SwashCache, fontdb};
use std::sync::Arc;

/// The locale the font system starts with. It matters for one thing here: Han
/// unification, i.e. which language's letter shapes a Chinese, Japanese or
/// Korean title gets. N5: [`ChromeFonts::set_language`] follows the user's
/// language from the first `fuchsia.intl` profile on.
const WM_LOCALE: &str = "en-US";

/// The chrome's interface family when the settings name none: Camellia's
/// (K6), shared with every application.
pub const DEFAULT_UI_FAMILY: &str = camellia_fonts::DEFAULT_INTERFACE_FAMILY;

/// The default when the database does not hold [`DEFAULT_UI_FAMILY`]: the K2
/// plan path and the packaged floor carry Roboto only.
const FLOOR_UI_FAMILY: &str = "Roboto";

/// [`DEFAULT_UI_FAMILY`] if `db` holds it, else [`FLOOR_UI_FAMILY`].
fn default_ui_family(db: &fontdb::Database) -> &'static str {
    let held = db.faces().any(|f| f.families.iter().any(|(name, _)| name == DEFAULT_UI_FAMILY));
    if held { DEFAULT_UI_FAMILY } else { FLOOR_UI_FAMILY }
}

/// The always-available Latin floor, shipped in the WM package by the
/// `chrome_font` resource in BUILD.gn.
///
/// This is not belt-and-braces: shaping against an **empty** `fontdb` is a
/// hard panic inside cosmic-text
/// (`shape.rs`: `font_iter.next().expect("no default font found")`), and a
/// panic in `camellia_wm` takes down the whole desktop. So the database must
/// never be empty, whatever the provider does. Roboto Regular is ~147 KiB of
/// package (not binary — it is read from `/pkg/data`, and blobfs dedups it
/// against the identical blob the font server serves), and it is the same
/// family `FontPlan::chrome()` asks the provider for, so degraded chrome looks
/// the same as healthy chrome for Latin titles.
const FLOOR_FONT_PATH: &str = "/pkg/data/fonts/Roboto-Regular.ttf";
/// The bold half of the floor. Titlebar text is bold, and nothing in the stack
/// synthesises a bold from a regular face, so the fallback path has to carry a
/// real one or it renders thinner than the provider path.
const FLOOR_BOLD_FONT_PATH: &str = "/pkg/data/fonts/Roboto-Bold.ttf";

/// What the two cache levels have done since start-up, for the B7 Inspect
/// tree. Mirrored into `WmMetrics` by `wm.rs`; nothing reads it back.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextCacheStats {
    /// Level 2: a title was drawn without re-shaping.
    pub title_hits: u64,
    /// Level 2: a title had to be fitted and shaped.
    pub title_misses: u64,
    pub title_evictions: u64,
    pub title_entries: u64,
    /// Level 1: glyph masks swash actually had to rasterize.
    pub glyph_raster_misses: u64,
    /// Level 1: masks currently resident.
    pub glyph_entries: u64,
}

/// The WM's cosmic-text state: a font database populated from the provider,
/// the shaped-title cache (B6 level 2), and the glyph rasterization cache
/// (B6 level 1).
///
/// Owned by `CamelliaWm` beside the rest of the render state and threaded as
/// `&mut` into the raster path. The WM message loop is single-threaded, so
/// there is no locking here — the same posture as the buffer rings and the
/// present scheduler.
pub struct ChromeFonts {
    font_system: FontSystem,
    /// **B6 level 1.** Per-`(glyph, font, size, subpixel bin)` alpha masks.
    /// It lives exactly as long as `ChromeFonts` does, which is the WM's
    /// lifetime — the one property B6 has to guarantee about it — and is
    /// dropped only when the whole font stack is invalidated
    /// ([`ChromeFonts::on_style_changed`]).
    swash_cache: SwashCache,
    /// **B6 level 2.** Whole shaped lines, so a re-raster that is not a
    /// re-*titling* never reaches cosmic-text at all.
    title_cache: ShapedTitleCache<Option<Arc<ShapedTitle>>>,
    /// Bumped whenever something outside the key can change what shaping
    /// produces: a theme reload, or (with G1) a scale change. See
    /// `render/title_cache.rs`.
    style_generation: u32,
    stats: TextCacheStats,
    face_count: usize,
    using_floor: bool,
    /// K4d: what the library registered, per asset, and its Inspect counters,
    /// so a font-set change adds and removes exactly the changed files.
    /// `None` on the plan and floor paths, which do not follow changes.
    library: Option<(camellia_fonts::Registered, Arc<camellia_fonts::LibraryStats>)>,
    /// K5: grid-fit glyph outlines (Windows-like) or not (macOS-like).
    /// K5, K11: hinting and stem darkening, as glyph cache keys have them.
    rendering: cosmic_text::CacheKeyFlags,
    /// K6a: the companion fonts the font system's fallback was built with.
    companions: &'static [(&'static str, &'static str)],
}

impl ChromeFonts {
    /// Builds the font system from the faces the provider returned.
    ///
    /// An empty `faces` — the provider was unroutable, or every family missed
    /// — is a supported state, not an error: the packaged Latin floor is
    /// loaded instead, so C1 still gets ASCII titles and, more importantly,
    /// the database is never empty. See [`FLOOR_FONT_PATH`].
    ///
    /// Deliberately **not** `FontSystem::new_with_fonts`, which calls
    /// `fontdb::Database::load_system_fonts()`. That walks the Linux system
    /// font directories, which do not exist on Fuchsia: it finds nothing,
    /// costs a pointless directory scan at every launch, and logs a warning
    /// for it. Building the database here and handing it to
    /// `new_with_locale_and_db` skips all of that.
    pub fn new(faces: Vec<camellia_fonts::LoadedFace>) -> Self {
        let files = faces.len();
        let plan = camellia_fonts::FontPlan::chrome();
        let mut db = fontdb::Database::new();
        for face in &faces {
            // `data` is an `Arc<FontData>` over a read-only mapping of the
            // provider's VMO (K2), so this shares physical pages with every
            // other process that mapped the same blob rather than copying.
            // Registering a `.ttc` registers every face in the collection,
            // which is how Noto Sans CJK's per-language families become
            // resolvable from one buffer.
            let ids = db.load_font_source(fontdb::Source::Binary(face.data.clone()));
            // What the file actually registered under. `GetTypeface` answers a
            // query, not a demand, and the response carries no family name, so
            // this is the only place a substitution becomes visible.
            let registered = registered_families(&db, &ids);
            log::info!(
                "camellia_wm fonts: '{}' -> [{}] ({} face(s))",
                face.label,
                registered.join(", "),
                ids.len()
            );
            if let Some(spec) = plan.families.iter().find(|s| s.label == face.label) {
                if let Some(mismatch) = camellia_fonts::verify_family(spec, &registered) {
                    log::warn!("camellia_wm fonts: {mismatch}");
                }
            }
        }

        Self::from_db(db, files)
    }

    /// Builds the font system from the whole collection (K4b): every face the
    /// font server lists, registered without parsing, each file mapped the
    /// first time cosmic-text reads it.
    pub fn from_library(library: &camellia_fonts::Library) -> Self {
        let mut db = fontdb::Database::new();
        let registered = camellia_fonts::install(&mut db, library);
        log::info!(
            "camellia_wm fonts: {} face(s) from the font library, registered lazily",
            registered.faces()
        );
        let mut fonts = Self::from_db(db, library.files.len());
        fonts.library = Some((registered, library.stats.clone()));
        fonts
    }

    /// K4d: whether this font system follows font-set changes.
    pub fn follows_library(&self) -> bool {
        self.library.is_some()
    }

    /// K4d: bring the database up to date after a font-set change: the faces
    /// of new files in, those of removed files out. The caller restyles
    /// (`on_style_changed` + `chrome_restyle_pending`), as for a theme change.
    pub async fn refresh_library(&mut self, change: camellia_fonts::FontSetChange) -> bool {
        let Some(stats) = self.library.as_ref().map(|(_, s)| s.clone()) else { return false };
        let Some(library) = camellia_fonts::refetch_library(stats).await else { return false };
        let Some((registered, _)) = self.library.as_mut() else { return false };
        // `db_mut` also drops cosmic-text's font-match cache.
        let (added, removed) =
            camellia_fonts::apply_change(self.font_system.db_mut(), registered, &library, change);
        self.face_count = self.font_system.db().len();
        log::info!("camellia_wm fonts: font set changed: +{added} -{removed} face(s)");
        added + removed > 0
    }

    /// The part both paths share: the floor, the generic families, the
    /// `FontSystem`. `files` is for the log line only.
    fn from_db(mut db: fontdb::Database, files: usize) -> Self {
        // Never leave the database empty (see FLOOR_FONT_PATH). This is also
        // the path taken when the provider answered but every family missed.
        let using_floor = db.is_empty();
        if using_floor {
            // Bold first and unconditionally: a missing bold is a silently
            // thinner titlebar, not an error, so it must not depend on the
            // regular load succeeding.
            if let Ok(bytes) = std::fs::read(FLOOR_BOLD_FONT_PATH) {
                db.load_font_source(fontdb::Source::Binary(std::sync::Arc::new(bytes)));
            } else {
                log::warn!(
                    "camellia_wm fonts: packaged bold floor {FLOOR_BOLD_FONT_PATH} unreadable; \
                     titlebar text will render at regular weight"
                );
            }
            match std::fs::read(FLOOR_FONT_PATH) {
                Ok(bytes) => {
                    db.load_font_source(fontdb::Source::Binary(std::sync::Arc::new(bytes)));
                    log::warn!(
                        "camellia_wm fonts: no typeface from fuchsia.fonts.Provider; \
                         falling back to the packaged Latin floor \
                         (CJK/emoji titles will render as tofu)"
                    );
                }
                // Nothing left to do: the package is malformed. Say so loudly
                // -- C1 must consult has_faces() before shaping, because an
                // empty database panics inside cosmic-text.
                Err(e) => log::error!(
                    "camellia_wm fonts: packaged floor font {FLOOR_FONT_PATH} unreadable \
                     ({e:?}); the chrome font database is EMPTY and shaping would panic"
                ),
            }
        }

        // cosmic-text's own defaults for the generic families are "Open Sans",
        // "Noto Sans Mono" and "DejaVu Serif", none of which Fuchsia ships — so
        // `Family::SansSerif` would resolve only by luck of the fallback chain.
        // Point them at what the plan actually fetched. Monospace and serif are
        // set for completeness: `FontPlan::chrome()` fetches neither and the WM
        // draws neither, so both still fall back today.
        db.set_sans_serif_family(default_ui_family(&db));
        db.set_monospace_family("Roboto Mono");
        db.set_serif_family("Roboto Slab");

        let face_count = db.len();
        let font_system = FontSystem::new_with_locale_and_db(WM_LOCALE.to_string(), db);

        log::info!(
            "camellia_wm fonts: {} typeface file(s) -> {} face(s) in the chrome font database{}",
            files,
            face_count,
            if using_floor { " (packaged floor)" } else { "" }
        );

        Self {
            font_system,
            swash_cache: SwashCache::new(),
            title_cache: ShapedTitleCache::new(crate::render::title_cache::MIN_CAPACITY),
            style_generation: 0,
            stats: TextCacheStats::default(),
            face_count,
            using_floor,
            library: None,
            rendering: cosmic_text::CacheKeyFlags::for_rendering(
                camellia_fonts::DEFAULT_HINTING,
                camellia_fonts::DEFAULT_STEM_DARKENING,
            ),
            companions: &[],
        }
    }

    /// Fetches the fonts and builds the font system from them: the whole
    /// library (K4b), else the chrome plan from `fuchsia.fonts.Provider`.
    ///
    /// Degrades rather than fails: an unroutable capability logs one warning
    /// inside `camellia_fonts` and yields an empty database.
    pub async fn load() -> Self {
        let root = fuchsia_inspect::component::inspector().root();
        // K4b: the whole collection when the server lists it; K2's fixed plan
        // when `fuchsia.fonts.experimental.Provider` is not routed.
        if let Some(library) = camellia_fonts::connect_library().await {
            camellia_fonts::record_inspect(root, "library", library.stats.clone());
            return Self::from_library(&library);
        }
        let faces = camellia_fonts::connect_and_fetch(&camellia_fonts::FontPlan::chrome()).await;
        let stats = std::sync::Arc::new(camellia_fonts::LibraryStats::default());
        stats.files.store(faces.len(), std::sync::atomic::Ordering::Relaxed);
        camellia_fonts::record_inspect(root, if faces.is_empty() { "none" } else { "plan" }, stats);
        Self::new(faces)
    }

    /// Whether any face is available to shape with.
    ///
    /// **C1 must check this before shaping.** It is normally true — the
    /// packaged floor guarantees it — and false only if that resource is
    /// missing from the package, but shaping against an empty database is a
    /// panic inside cosmic-text, not an empty result.
    pub fn has_faces(&self) -> bool {
        self.face_count > 0
    }

    /// Whether the database came from the packaged floor rather than from
    /// `fuchsia.fonts.Provider` — i.e. Latin only, no CJK or emoji.
    /// Diagnostics and tests.
    #[allow(dead_code)] // diagnostics; exercised by the unit tests.
    pub fn using_floor(&self) -> bool {
        self.using_floor
    }

    /// Number of faces in the database. A `.ttc` contributes one per typeface
    /// it contains, so this is larger than the number of files fetched.
    #[allow(dead_code)] // diagnostics; exercised by the unit tests.
    pub fn face_count(&self) -> usize {
        self.face_count
    }

    /// The font system, for shaping and layout.
    #[allow(dead_code)] // diagnostics; exercised by the unit tests.
    pub fn font_system(&mut self) -> &mut FontSystem {
        &mut self.font_system
    }

    /// Both halves at once.
    ///
    /// Rasterizing a laid-out glyph needs the swash cache *and* the font system
    /// together, and borrowing them through two `&mut self` calls does not
    /// type-check.
    pub fn parts(&mut self) -> (&mut FontSystem, &mut SwashCache) {
        (&mut self.font_system, &mut self.swash_cache)
    }

    // --- B6: the cached text path ------------------------------------

    /// Fits and shapes `title` for an `avail_px`-wide slot, hitting the
    /// level-2 cache when the same request has been served before.
    ///
    /// `None` means "there is nothing to draw here" — no faces, no room, or an
    /// empty title — and is itself cached, because discovering it costs the
    /// same ellipsis search as a real answer.
    ///
    /// The returned `Arc` is a clone, not a borrow, so the caller can go
    /// straight on to [`Self::raster_title`] without fighting the borrow
    /// checker; that is the reason B6 flattened `ShapedTitle` out of its
    /// `cosmic_text::Buffer` (design §8.1).
    pub fn shape_title(
        &mut self,
        title: &str,
        avail_px: u32,
        style: TitleStyle,
    ) -> Option<Arc<ShapedTitle>> {
        // Guarded here rather than in `layout_title` so the check is impossible
        // to skip: shaping against an empty `fontdb` panics inside cosmic-text,
        // and a panic in the WM is the whole desktop (see FLOOR_FONT_PATH).
        if !self.has_faces() {
            return None;
        }
        // Split the borrow: the cache and the font system are disjoint fields,
        // which the closure below needs and `&mut self` would not give it.
        let Self { font_system, title_cache, style_generation, .. } = self;
        let generation = *style_generation;
        let out = title_cache.get_or_insert(title, avail_px, generation, style.font_px, || {
            title_text::layout_title(font_system, title, avail_px as f32, style).map(Arc::new)
        });
        let s = title_cache.stats();
        self.stats.title_hits = s.hits;
        self.stats.title_misses = s.misses;
        self.stats.title_evictions = s.evictions;
        self.stats.title_entries = title_cache.len() as u64;
        out
    }

    /// Blits a shaped title into `pix`, left-aligned at `origin_x` and
    /// vertically centred in a `box_h`-tall bar.
    ///
    /// Level-1 misses are counted by sampling the swash cache's size either
    /// side of the blit: `get_image` reports no hit/miss of its own, and its
    /// map only ever grows, so the delta is exactly the number of glyphs swash
    /// had to rasterize. Two samples per title, nothing per glyph — see design
    /// §8.4.
    pub fn raster_title(
        &mut self,
        shaped: &ShapedTitle,
        pix: &mut tiny_skia::PixmapMut<'_>,
        origin_x: i32,
        box_h: u32,
        color: crate::chrome::Rgba,
    ) {
        let before = self.swash_cache.image_cache.len();
        let flags = self.rendering;
        let (font_system, swash) = self.parts();
        title_text::raster_title(font_system, swash, shaped, pix, origin_x, box_h, color, flags);
        let after = self.swash_cache.image_cache.len();
        self.stats.glyph_raster_misses += (after - before) as u64;
        self.stats.glyph_entries = after as u64;
    }

    /// Something outside the cache key changed what shaping would produce — a
    /// theme reload (A4), or a scale change (G1).
    ///
    /// Level 2 is invalidated by the bump alone; the stale entries are then
    /// evicted as ordinary cold entries rather than swept (design §8.3).
    /// Level 1 **is** cleared, because a font-size or font-database change
    /// invalidates every mask in it at once, and it is otherwise unbounded by
    /// design (§3.4) — this is the single moment where leaving it would be a
    /// real leak rather than a bounded working set.
    pub fn on_style_changed(&mut self) {
        self.style_generation = self.style_generation.wrapping_add(1);
        self.swash_cache.image_cache.clear();
        self.swash_cache.outline_command_cache.clear();
        self.stats.glyph_entries = 0;
    }

    /// K4c: the family `Family::SansSerif` -- every title -- resolves to.
    /// `None` is [`DEFAULT_UI_FAMILY`] (or the Roboto floor without it).
    /// The caller must follow a change with
    /// [`Self::on_style_changed`], which `reapply_config` always does, so the
    /// shaped-title cache cannot serve the old family.
    pub fn set_ui_family(&mut self, family: Option<&str>) {
        let family = match family {
            Some(family) => family,
            None => default_ui_family(self.font_system.db()),
        };
        if self.font_system.db().family_name(&fontdb::Family::SansSerif) != family {
            log::info!("camellia_wm fonts: interface family -> {family:?}");
            // `db_mut` also drops cosmic-text's font-match cache.
            self.font_system.db_mut().set_sans_serif_family(family);
        }
        // K6a: the family's companion fonts lead the per-script fallback, as
        // in every app (`camellia_fonts::companions`). cosmic-text reads a
        // fallback only when a system is built, so a change rebuilds it
        // around the same database.
        let wanted = camellia_fonts::companions_of(Some(family));
        if self.companions != wanted {
            log::info!("camellia_wm fonts: {} companion font(s) for {family:?}", wanted.len());
            let locale = self.font_system.locale().to_string();
            self.rebuild(locale);
        }
    }

    /// N5: shape titles for this language (a BCP-47 tag). Returns whether it
    /// changed; the caller then restyles, as for [`Self::refresh_library`].
    pub fn set_language(&mut self, language: &str) -> bool {
        if self.font_system.locale() == language {
            return false;
        }
        log::info!("camellia_wm fonts: language -> {language:?}");
        self.rebuild(language.to_string());
        true
    }

    /// A font system for `locale` and the interface family's companions, both
    /// of which cosmic-text reads only at construction, around the same
    /// database.
    fn rebuild(&mut self, locale: String) {
        let placeholder =
            FontSystem::new_with_locale_and_db(String::new(), fontdb::Database::new());
        let (_, db) = std::mem::replace(&mut self.font_system, placeholder).into_locale_and_db();
        let family = db.family_name(&fontdb::Family::SansSerif).to_string();
        self.companions = camellia_fonts::companions_of(Some(&family));
        self.font_system = FontSystem::new_with_locale_and_db_and_fallback(
            locale,
            db,
            camellia_fonts::CompanionFallback::for_interface(Some(&family)),
        );
    }

    /// K5, K11: how title glyphs are drawn. Like `set_ui_family`, the caller
    /// follows a change with [`Self::on_style_changed`] so every title
    /// re-rasters.
    pub fn set_rendering(&mut self, hinting: bool, stem_darkening: bool) {
        let rendering = cosmic_text::CacheKeyFlags::for_rendering(hinting, stem_darkening);
        if self.rendering != rendering {
            log::info!("camellia_wm fonts: hinting {hinting}, stem darkening {stem_darkening}");
            self.rendering = rendering;
        }
    }

    /// The family titles shape with. Diagnostics and tests.
    #[allow(dead_code)]
    pub fn ui_family(&self) -> &str {
        self.font_system.db().family_name(&fontdb::Family::SansSerif)
    }

    /// The number of windows the WM is managing, so the level-2 cache can size
    /// itself to the working set (design §3.3).
    pub fn set_window_count(&mut self, windows: usize) {
        self.title_cache.set_window_count(windows);
        self.stats.title_entries = self.title_cache.len() as u64;
        self.stats.title_evictions = self.title_cache.stats().evictions;
    }

    /// Cache counters for the B7 Inspect tree.
    pub fn cache_stats(&self) -> TextCacheStats {
        self.stats
    }

    /// The current style generation. Diagnostics and tests.
    #[allow(dead_code)] // diagnostics; exercised by the unit tests.
    pub fn style_generation(&self) -> u32 {
        self.style_generation
    }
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

impl std::fmt::Debug for ChromeFonts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Neither FontSystem nor SwashCache is usefully printable, and
        // FontSystem's own Debug walks the whole database.
        f.debug_struct("ChromeFonts").field("face_count", &self.face_count).finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cosmic_text::{Attrs, Buffer, Metrics, Shaping};

    /// The test package ships the same `chrome_font` resource the WM package
    /// does, so tests read the production path.
    const TEST_FONT_PATH: &str = FLOOR_FONT_PATH;

    /// Lays out `text` and counts the glyphs that resolved to a real outline.
    /// `glyph_id == 0` is `.notdef` (tofu), which does not count.
    fn resolved_glyphs(fonts: &mut ChromeFonts, text: &str) -> usize {
        let mut buffer = Buffer::new(fonts.font_system(), Metrics::new(14.0, 18.0));
        buffer.set_text(text, &Attrs::new(), Shaping::Advanced, None);
        buffer.shape_until_scroll(fonts.font_system(), false);
        buffer.layout_runs().map(|run| run.glyphs.iter().filter(|g| g.glyph_id != 0).count()).sum()
    }

    /// The degradation contract C1 depends on, and the reason the packaged
    /// floor exists: with **no** faces from the provider the WM must still
    /// shape Latin. Note what this is really guarding — shaping against an
    /// empty `fontdb` is a hard panic inside cosmic-text
    /// (`expect("no default font found")`), which in the WM means the desktop
    /// dies. So "provider absent" must never produce an empty database.
    #[fuchsia::test]
    fn no_provider_faces_falls_back_to_the_packaged_floor() {
        let mut fonts = ChromeFonts::new(Vec::new());
        assert!(fonts.using_floor());
        assert!(fonts.has_faces());
        assert_eq!(resolved_glyphs(&mut fonts, "Camellia"), 8);
    }

    /// The floor is a fallback, not an addition: when the provider delivers,
    /// the WM must not also load the packaged copy (it would be a redundant
    /// duplicate of a face the provider already mapped).
    #[fuchsia::test]
    fn provider_faces_suppress_the_packaged_floor() {
        let fonts = ChromeFonts::new(vec![test_face()]);
        assert!(!fonts.using_floor());
        assert_eq!(fonts.face_count(), 1);
    }

    /// A fetched face reaches the database and shapes Latin text.
    #[fuchsia::test]
    fn a_loaded_face_is_resolvable_and_shapes_latin() {
        let mut fonts = ChromeFonts::new(vec![test_face()]);

        assert!(fonts.has_faces());
        assert_eq!(fonts.face_count(), 1);
        // "Camellia" is 8 characters, all covered by a Latin face.
        assert_eq!(resolved_glyphs(&mut fonts, "Camellia"), 8);
    }

    /// N5: a language change rebuilds the font system once, around the same
    /// faces, and keeps the interface family and its companions.
    #[fuchsia::test]
    fn the_language_changes_and_the_faces_stay() {
        let mut fonts = ChromeFonts::new(vec![test_face()]);
        fonts.set_ui_family(Some("IBM Plex Sans"));
        let faces = fonts.font_system().db().len();
        assert!(fonts.set_language("ja"));
        assert!(!fonts.set_language("ja"), "the same language is no change");
        assert_eq!(fonts.font_system().locale(), "ja");
        assert_eq!(fonts.ui_family(), "IBM Plex Sans");
        assert_eq!(fonts.font_system().db().len(), faces);
        // And a font change keeps the language.
        fonts.set_ui_family(Some("Roboto"));
        assert_eq!(fonts.font_system().locale(), "ja");
        assert_eq!(resolved_glyphs(&mut fonts, "Camellia"), 8);
    }

    /// The generic-family defaults must point at what the plan fetches, not at
    /// cosmic-text's Linux-flavoured guesses ("Open Sans" etc.), which Fuchsia
    /// does not ship. A titlebar asking for `Family::SansSerif` has to land on
    /// Roboto by name.
    #[fuchsia::test]
    fn sans_serif_resolves_to_the_family_the_plan_fetches() {
        let mut fonts = ChromeFonts::new(vec![test_face()]);
        let db = fonts.font_system().db();

        assert_eq!(db.family_name(&fontdb::Family::SansSerif), "Roboto");
        let id = db
            .query(&fontdb::Query { families: &[fontdb::Family::SansSerif], ..Default::default() })
            .expect("SansSerif resolves once a sans face is loaded");
        assert_eq!(db.face(id).expect("face info").families[0].0, "Roboto");
    }

    /// K4c: the interface choice repoints `SansSerif`, and clearing it
    /// restores the default, so a reset in Settings is a real reset.
    #[fuchsia::test]
    fn the_interface_family_follows_the_setting_and_resets() {
        // The test face is Roboto, so the default here is the floor's.
        let mut fonts = ChromeFonts::new(vec![test_face()]);
        assert_eq!(fonts.ui_family(), FLOOR_UI_FAMILY);
        fonts.set_ui_family(Some("Noto Sans"));
        assert_eq!(fonts.ui_family(), "Noto Sans");
        fonts.set_ui_family(None);
        assert_eq!(fonts.ui_family(), FLOOR_UI_FAMILY);
    }

    /// K5: the flag reaches the rasteriser -- hinted and unhinted masks of the
    /// same title differ, and switching back reproduces the first exactly.
    #[fuchsia::test]
    fn hinting_changes_the_title_raster_and_is_reversible() {
        let mut fonts = ChromeFonts::new(vec![test_face()]);
        let style = TitleStyle { font_px: 13.0, color: crate::chrome::Rgba::opaque(255, 255, 255) };
        let shaped = fonts.shape_title("Camellia Settings", 400, style).expect("shapes");
        let raster = |fonts: &mut ChromeFonts| {
            let mut pixmap = tiny_skia::Pixmap::new(400, 28).unwrap();
            fonts.raster_title(&shaped, &mut pixmap.as_mut(), 8, 28, style.color);
            pixmap.data().to_vec()
        };
        fonts.set_rendering(true, false);
        let hinted = raster(&mut fonts);
        fonts.set_rendering(false, false);
        let smooth = raster(&mut fonts);
        assert_ne!(hinted, smooth, "hinting must change the glyph masks");
        fonts.set_rendering(true, true);
        assert_eq!(raster(&mut fonts), hinted, "hinted text is never darkened");
        // K11: darkening adds ink and moves nothing: the row and column with
        // half the ink on either side stay where they are.
        fonts.set_rendering(false, true);
        let dark = raster(&mut fonts);
        let ink = |p: &[u8]| p.iter().map(|&v| u64::from(v)).sum::<u64>();
        assert!(ink(&dark) > ink(&smooth) * 110 / 100, "{} {}", ink(&dark), ink(&smooth));
        let middle = |p: &[u8]| {
            let (mut x, mut y) = (0u64, 0u64);
            for (i, &v) in p.iter().enumerate() {
                x += (i as u64 / 4 % 400) * u64::from(v);
                y += (i as u64 / 4 / 400) * u64::from(v);
            }
            (x as f64 / ink(p) as f64, y as f64 / ink(p) as f64)
        };
        let (a, b) = (middle(&smooth), middle(&dark));
        assert!((a.1 - b.1).abs() < 0.1, "moved up or down: {a:?} {b:?}");
        assert!((a.0 - b.0).abs() < 0.5, "moved sideways: {a:?} {b:?}");
    }

    fn test_face() -> camellia_fonts::LoadedFace {
        let bytes = std::fs::read(TEST_FONT_PATH).expect("packaged test font");
        camellia_fonts::LoadedFace {
            label: "sans-serif".to_string(),
            data: std::sync::Arc::new(camellia_fonts::FontData::from_vec(bytes)),
            font_index: 0,
            buffer_id: 1,
        }
    }
}
