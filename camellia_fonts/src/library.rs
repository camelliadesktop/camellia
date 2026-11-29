// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! The whole collection, lazily (ROADMAP_WM K4b).
//!
//! K2's [`crate::FontPlan`] fetched five faces by name. A [`Library`] lists
//! **every** face the font server has (`fuchsia.fonts.experimental.Provider`),
//! holds one VMO handle per file -- a duplicate of the server's single VMO, so
//! no memory object is duplicated -- and [`install`]s every face into a
//! `fontdb` without parsing it. A file is mapped only when cosmic-text first
//! reads it, and never copied.
//!
//! All FIDL happens in [`connect_library`], at bootstrap. The render thread
//! only ever maps: cosmic-text reads face data for nearly every face on its
//! first match of an `Attrs` (its variable-weight check,
//! `cosmic-text-0.19.0/src/font/system.rs:36-43`), so a lazy *fetch* would put
//! a round trip per file on the render thread. Design:
//! `documentation/k4b_lazy_font_library.md`.

use crate::cache::FontData;
use cosmic_text::fontdb;
use fidl_fuchsia_fonts as fonts;
use fidl_fuchsia_fonts_experimental as fonts_exp;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

/// Names a client asks for that the collection carries under another name;
/// each pair adds the second name to the first family's faces. Two kinds:
/// the names cosmic-text's unix fallback list asks for
/// (`font/fallback/unix.rs`), and (K8) the familiar names documents and apps
/// ask for. The font server's catalog has the same aliases, but the listing
/// clients register from carries file names only, so without these a client
/// asking for "Arial" would fall back to the default font, not Arimo.
const COSMIC_TEXT_ALIASES: &[(&str, &str)] = &[
    // Metric-compatible with the Microsoft core fonts, so a document keeps
    // its line breaks.
    ("Arimo", "Arial"),
    ("Tinos", "Times New Roman"),
    ("Cousine", "Courier New"),
    // K6c: the variable build's file name is "Inter Variable".
    ("Inter Variable", "Inter"),
    ("Noto Naskh Arabic UI", "Noto Sans Arabic"),
    ("Noto Sans Bengali UI", "Noto Sans Bengali"),
    ("Noto Sans Devanagari UI", "Noto Sans Devanagari"),
    ("Noto Sans Gujarati UI", "Noto Sans Gujarati"),
    ("Noto Sans Malayalam UI", "Noto Sans Malayalam"),
    ("Noto Sans Tamil UI", "Noto Sans Tamil"),
    ("Noto Sans Thai UI", "Noto Sans Thai"),
];

/// One listed face, as plain data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListedFace {
    pub asset_id: u32,
    pub font_index: u32,
    pub family: String,
    pub slant: fonts::Slant,
    pub weight: u16,
    /// The FIDL's 1..=9 width scale (5 = normal).
    pub width: u16,
    pub generic: Option<fonts::GenericFontFamily>,
}

impl ListedFace {
    /// `None` for an entry missing the fields a face cannot do without.
    pub fn from_info(info: &fonts_exp::TypefaceInfo) -> Option<Self> {
        let style = info.style.as_ref();
        Some(Self {
            asset_id: info.asset_id?,
            font_index: info.font_index.unwrap_or(0),
            family: info.family.as_ref()?.name.clone(),
            slant: style.and_then(|s| s.slant).unwrap_or(fonts::Slant::Upright),
            weight: style.and_then(|s| s.weight).unwrap_or(fonts::WEIGHT_NORMAL),
            width: style.and_then(|s| s.width).map(|w| w.into_primitive() as u16).unwrap_or(5),
            generic: info.generic_family,
        })
    }

    /// The listing carries no PostScript name, but cosmic-text consults it:
    /// `!face.post_script_name.contains("Emoji")` is how it keeps emoji out of
    /// ordinary text (`font/system.rs:36`). Family without spaces, plus the
    /// style, preserves that and is unique enough for logs.
    pub fn synthetic_postscript_name(&self) -> String {
        let slant = match self.slant {
            fonts::Slant::Upright => "",
            fonts::Slant::Italic => "Italic",
            fonts::Slant::Oblique => "Oblique",
        };
        format!("{}-{}{slant}", self.family.replace(' ', ""), self.weight)
    }

    /// The family names this face registers under: its own, then any name
    /// cosmic-text asks for instead.
    pub fn family_names(&self) -> Vec<String> {
        let mut names = vec![self.family.clone()];
        names.extend(
            COSMIC_TEXT_ALIASES
                .iter()
                .filter(|(real, _)| *real == self.family)
                .map(|(_, alias)| alias.to_string()),
        );
        names
    }
}

/// Counters for the `root/fonts` Inspect node, shared with every [`LazyFont`].
#[derive(Debug, Default)]
pub struct LibraryStats {
    pub files: AtomicUsize,
    pub faces: AtomicUsize,
    pub files_mapped: AtomicUsize,
}

/// One font file: its handle now, its mapping on first read.
pub struct LazyFont {
    asset_id: u32,
    vmo: Option<zx::Vmo>,
    size: usize,
    mapped: OnceLock<FontData>,
    stats: Arc<LibraryStats>,
}

impl std::fmt::Debug for LazyFont {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LazyFont")
            .field("asset_id", &self.asset_id)
            .field("size", &self.size)
            .field("mapped", &self.is_mapped())
            .finish()
    }
}

impl LazyFont {
    pub fn new(asset_id: u32, vmo: Option<zx::Vmo>, size: usize, stats: Arc<LibraryStats>) -> Self {
        Self { asset_id, vmo, size, mapped: OnceLock::new(), stats }
    }

    pub fn is_mapped(&self) -> bool {
        self.mapped.get().is_some()
    }
}

impl AsRef<[u8]> for LazyFont {
    fn as_ref(&self) -> &[u8] {
        self.mapped
            .get_or_init(|| {
                // A file whose handle never arrived, or whose mapping fails,
                // reads as empty: fontdb and cosmic-text then skip the face
                // (tofu for what only it covered), which is the degradation
                // every other path here has too.
                let data = self.vmo.as_ref().and_then(|vmo| {
                    FontData::map_vmo(vmo, self.size)
                        .map_err(|e| {
                            log::warn!(
                                "camellia_fonts: mapping asset {} failed ({e:?})",
                                self.asset_id
                            )
                        })
                        .ok()
                });
                match data {
                    Some(data) => {
                        self.stats.files_mapped.fetch_add(1, Ordering::Relaxed);
                        data
                    }
                    None => FontData::from_vec(Vec::new()),
                }
            })
            .as_ref()
    }
}

/// The listed collection and one lazy source per file.
#[derive(Debug, Default)]
pub struct Library {
    pub faces: Vec<ListedFace>,
    pub files: BTreeMap<u32, Arc<LazyFont>>,
    pub stats: Arc<LibraryStats>,
}

/// Every face the server lists, page by page until the empty page.
pub async fn list_all(
    provider: &fonts_exp::ProviderProxy,
) -> Result<Vec<ListedFace>, anyhow::Error> {
    let (iterator, server_end) =
        fidl::endpoints::create_proxy::<fonts_exp::ListTypefacesIteratorMarker>();
    provider
        .list_typefaces(&fonts_exp::ListTypefacesRequest::default(), server_end)
        .await?
        .map_err(|e| anyhow::anyhow!("ListTypefaces: {e:?}"))?;
    let mut faces = Vec::new();
    loop {
        let page = iterator.get_next().await?.results.unwrap_or_default();
        if page.is_empty() {
            return Ok(faces);
        }
        faces.extend(page.iter().filter_map(ListedFace::from_info));
    }
}

/// Lists the collection and fetches one handle per file, all requests in
/// flight at once. `Err` means the protocol is unusable (not routed, or the
/// server is gone), which the caller answers with K2's plan.
pub async fn fetch_library(provider: &fonts_exp::ProviderProxy) -> Result<Library, anyhow::Error> {
    fetch_library_with(provider, Arc::new(LibraryStats::default())).await
}

/// [`fetch_library`] counting into existing `stats`, so a re-fetch after a
/// font-set change keeps one set of Inspect counters.
pub async fn fetch_library_with(
    provider: &fonts_exp::ProviderProxy,
    stats: Arc<LibraryStats>,
) -> Result<Library, anyhow::Error> {
    let faces = list_all(provider).await?;
    let mut ids: Vec<u32> = faces.iter().map(|f| f.asset_id).collect();
    ids.sort_unstable();
    ids.dedup();

    let replies =
        futures::future::join_all(ids.iter().map(|&id| provider.get_typeface_by_id(id))).await;
    let mut files = BTreeMap::new();
    for (id, reply) in ids.into_iter().zip(replies) {
        let buffer = match reply {
            Ok(Ok(response)) => response.buffer,
            Ok(Err(e)) => {
                log::warn!("camellia_fonts: asset {id}: {e:?}; its faces will be skipped");
                None
            }
            Err(e) => return Err(e.into()),
        };
        let (vmo, size) = match buffer {
            Some(b) => (Some(b.vmo), b.size as usize),
            None => (None, 0),
        };
        files.insert(id, Arc::new(LazyFont::new(id, vmo, size, stats.clone())));
    }
    stats.files.store(files.len(), Ordering::Relaxed);
    stats.faces.store(faces.len(), Ordering::Relaxed);
    Ok(Library { faces, files, stats })
}

/// K4d: connect again and fetch the library after a font-set change, counting
/// into the first fetch's `stats`. `None` (after a WARN) if that fails.
pub async fn refetch_library(stats: Arc<LibraryStats>) -> Option<Library> {
    let provider =
        fuchsia_component::client::connect_to_protocol::<fonts_exp::ProviderMarker>().ok()?;
    fetch_library_with(&provider, stats)
        .await
        .map_err(|e| log::warn!("camellia_fonts: re-fetching the library failed ({e})"))
        .ok()
}

/// Connects to `fuchsia.fonts.experimental.Provider` and fetches the library.
/// `None` (after one log line) if it is not usable.
pub async fn connect_library() -> Option<Library> {
    let started = zx::MonotonicInstant::get();
    let provider =
        fuchsia_component::client::connect_to_protocol::<fonts_exp::ProviderMarker>().ok()?;
    match fetch_library(&provider).await {
        Ok(library) => {
            log::info!(
                "camellia_fonts: library of {} faces in {} files in {} ms",
                library.faces.len(),
                library.files.len(),
                (zx::MonotonicInstant::get() - started).into_millis()
            );
            Some(library)
        }
        Err(e) => {
            log::info!(
                "camellia_fonts: fuchsia.fonts.experimental.Provider unusable ({e}); \
                 falling back to the fixed font plan"
            );
            None
        }
    }
}

fn stretch(width: u16) -> fontdb::Stretch {
    match width {
        1 => fontdb::Stretch::UltraCondensed,
        2 => fontdb::Stretch::ExtraCondensed,
        3 => fontdb::Stretch::Condensed,
        4 => fontdb::Stretch::SemiCondensed,
        6 => fontdb::Stretch::SemiExpanded,
        7 => fontdb::Stretch::Expanded,
        8 => fontdb::Stretch::ExtraExpanded,
        9 => fontdb::Stretch::UltraExpanded,
        _ => fontdb::Stretch::Normal,
    }
}

/// The `fontdb` record for one listed face, sourced from `source`.
pub fn face_info(face: &ListedFace, source: fontdb::Source) -> fontdb::FaceInfo {
    fontdb::FaceInfo {
        id: fontdb::ID::dummy(),
        source,
        index: face.font_index,
        families: face
            .family_names()
            .into_iter()
            .map(|n| (n, fontdb::Language::English_UnitedStates))
            .collect(),
        post_script_name: face.synthetic_postscript_name(),
        style: match face.slant {
            fonts::Slant::Upright => fontdb::Style::Normal,
            fonts::Slant::Italic => fontdb::Style::Italic,
            fonts::Slant::Oblique => fontdb::Style::Oblique,
        },
        weight: fontdb::Weight(face.weight),
        stretch: stretch(face.width),
        monospaced: face.generic == Some(fonts::GenericFontFamily::Monospace),
    }
}

/// What [`install`] registered: the fontdb ids each asset's faces got, so a
/// later [`apply_update`] can remove exactly a removed file's faces.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Registered {
    pub by_asset: BTreeMap<u32, Vec<fontdb::ID>>,
}

impl Registered {
    pub fn faces(&self) -> usize {
        self.by_asset.values().map(Vec::len).sum()
    }
}

fn install_assets(
    db: &mut fontdb::Database,
    library: &Library,
    wanted: impl Fn(u32) -> bool,
    registered: &mut Registered,
) -> usize {
    let mut n = 0;
    for face in library.faces.iter().filter(|f| wanted(f.asset_id)) {
        let Some(file) = library.files.get(&face.asset_id) else { continue };
        let source = fontdb::Source::Binary(file.clone());
        let id = db.push_face_info(face_info(face, source));
        registered.by_asset.entry(face.asset_id).or_default().push(id);
        n += 1;
    }
    n
}

/// Registers every face of `library` in `db` without parsing anything.
pub fn install(db: &mut fontdb::Database, library: &Library) -> Registered {
    let mut registered = Registered::default();
    install_assets(db, library, |_| true, &mut registered);
    registered
}

/// K4d: bring `db` from what `registered` says it holds to `new`. Faces of
/// files that are new are registered (lazily, as by [`install`]); faces of
/// files that are gone are removed. Files present in both are untouched --
/// asset ids are stable for the server's lifetime, so an unchanged id is an
/// unchanged file. Returns (faces added, faces removed).
pub fn apply_update(
    db: &mut fontdb::Database,
    registered: &mut Registered,
    new: &Library,
) -> (usize, usize) {
    let gone: Vec<u32> =
        registered.by_asset.keys().copied().filter(|id| !new.files.contains_key(id)).collect();
    let mut removed = 0;
    for id in gone {
        for face in registered.by_asset.remove(&id).unwrap_or_default() {
            db.remove_face(face);
            removed += 1;
        }
    }
    let known: std::collections::BTreeSet<u32> = registered.by_asset.keys().copied().collect();
    let added = install_assets(db, new, |id| !known.contains(&id), registered);
    (added, removed)
}

/// What [`watch_font_set`] reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FontSetChange {
    /// The set changed; asset ids of unchanged files are still valid, so a
    /// diff ([`apply_update`]) is enough.
    Updated,
    /// The font server went away and a listener was registered with its
    /// successor. Asset ids are only stable for one server's lifetime, so a
    /// diff could mistake a reused id for an unchanged file: resynchronise
    /// from scratch ([`resync`]).
    Reconnected,
}

/// K4d: call `on_change` every time the font server's set changes. Registers
/// a `fuchsia.fonts.FontSetEventListener` and serves it; acknowledges each
/// event only after `on_change` returns, so the server never runs ahead of a
/// client still applying a change.
///
/// If the server goes away (a crash, or a restart), this re-registers with
/// its successor -- once a second while it is absent -- and reports
/// [`FontSetChange::Reconnected`], because a client subscribed to a dead
/// server would otherwise miss every later install and removal, silently.
/// Returns only if `fuchsia.fonts.Provider` cannot be connected at all.
pub async fn watch_font_set<F, Fut>(mut on_change: F)
where
    F: FnMut(FontSetChange) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    use futures::TryStreamExt;
    let mut first = true;
    loop {
        let Ok(provider) =
            fuchsia_component::client::connect_to_protocol::<fonts::ProviderMarker>()
        else {
            return;
        };
        let (client, mut stream) =
            fidl::endpoints::create_request_stream::<fonts::FontSetEventListenerMarker>();
        match provider.register_font_set_event_listener(client).await {
            Ok(()) => {
                if !first {
                    log::info!("camellia_fonts: the font server restarted; resynchronising");
                    on_change(FontSetChange::Reconnected).await;
                }
                first = false;
                while let Ok(Some(fonts::FontSetEventListenerRequest::OnFontSetUpdated {
                    responder,
                    ..
                })) = stream.try_next().await
                {
                    log::info!("camellia_fonts: the font set changed");
                    on_change(FontSetChange::Updated).await;
                    let _ = responder.send();
                }
            }
            Err(e) if first => {
                log::info!("camellia_fonts: font-set changes unavailable ({e:?})");
                return;
            }
            Err(_) => {}
        }
        fuchsia_async::Timer::new(fuchsia_async::MonotonicDuration::from_seconds(1)).await;
    }
}

/// K4d: drop every face the library registered and register `library` afresh.
/// For a [`FontSetChange::Reconnected`]. Faces the library did not register
/// (a toolkit's embedded ones) are untouched. Returns (added, removed).
pub fn resync(
    db: &mut fontdb::Database,
    registered: &mut Registered,
    library: &Library,
) -> (usize, usize) {
    let removed = registered.faces();
    for face in std::mem::take(&mut registered.by_asset).into_values().flatten() {
        db.remove_face(face);
    }
    *registered = install(db, library);
    (registered.faces(), removed)
}

/// Either kind of change, applied.
pub fn apply_change(
    db: &mut fontdb::Database,
    registered: &mut Registered,
    library: &Library,
    change: FontSetChange,
) -> (usize, usize) {
    match change {
        FontSetChange::Updated => apply_update(db, registered, library),
        FontSetChange::Reconnected => resync(db, registered, library),
    }
}

/// Publishes `stats` as `root/fonts` (or under whatever `node` is), read live.
pub fn record_inspect(
    node: &fuchsia_inspect::Node,
    source: &'static str,
    stats: Arc<LibraryStats>,
) {
    node.record_lazy_child("fonts", move || {
        let stats = stats.clone();
        Box::pin(async move {
            let inspector = fuchsia_inspect::Inspector::default();
            let root = inspector.root();
            root.record_string("source", source);
            root.record_uint("files", stats.files.load(Ordering::Relaxed) as u64);
            root.record_uint("faces", stats.faces.load(Ordering::Relaxed) as u64);
            root.record_uint("files_mapped", stats.files_mapped.load(Ordering::Relaxed) as u64);
            Ok(inspector)
        })
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(asset: u32, family: &str, weight: u16, slant: fonts::Slant) -> fonts_exp::TypefaceInfo {
        fonts_exp::TypefaceInfo {
            asset_id: Some(asset),
            font_index: Some(2),
            family: Some(fonts::FamilyName { name: family.into() }),
            style: Some(fonts::Style2 {
                slant: Some(slant),
                weight: Some(weight),
                width: Some(fonts::Width::Condensed),
                ..Default::default()
            }),
            generic_family: Some(fonts::GenericFontFamily::Monospace),
            ..Default::default()
        }
    }

    #[test]
    fn a_listing_entry_converts_with_every_field() {
        let face =
            ListedFace::from_info(&info(7, "Roboto Mono", 700, fonts::Slant::Italic)).unwrap();
        assert_eq!(face.asset_id, 7);
        assert_eq!(face.font_index, 2);
        assert_eq!(face.width, 3);
        assert_eq!(face.synthetic_postscript_name(), "RobotoMono-700Italic");
        let fi = face_info(&face, fontdb::Source::Binary(Arc::new(Vec::<u8>::new())));
        assert!(fi.monospaced);
        assert_eq!(fi.weight, fontdb::Weight(700));
        assert_eq!(fi.style, fontdb::Style::Italic);
        assert_eq!(fi.stretch, fontdb::Stretch::Condensed);
        assert_eq!(fi.index, 2);
    }

    #[test]
    fn entries_without_an_asset_or_family_are_dropped() {
        assert!(ListedFace::from_info(&fonts_exp::TypefaceInfo::default()).is_none());
        let mut no_family = info(1, "x", 400, fonts::Slant::Upright);
        no_family.family = None;
        assert!(ListedFace::from_info(&no_family).is_none());
    }

    #[test]
    fn emoji_stays_detectable_and_cosmic_text_names_are_added() {
        let emoji = ListedFace::from_info(&info(1, "Noto Color Emoji", 400, fonts::Slant::Upright))
            .unwrap();
        assert!(emoji.synthetic_postscript_name().contains("Emoji"));
        let thai = ListedFace::from_info(&info(2, "Noto Sans Thai UI", 400, fonts::Slant::Upright))
            .unwrap();
        assert_eq!(thai.family_names(), ["Noto Sans Thai UI", "Noto Sans Thai"]);
        let roboto = ListedFace::from_info(&info(3, "Roboto", 400, fonts::Slant::Upright)).unwrap();
        assert_eq!(roboto.family_names(), ["Roboto"]);
    }

    /// K8: the familiar names reach the faces that stand in for them.
    #[test]
    fn familiar_names_are_aliases_of_their_stand_ins() {
        for (family, alias) in [
            ("Arimo", "Arial"),
            ("Tinos", "Times New Roman"),
            ("Cousine", "Courier New"),
            ("Inter Variable", "Inter"),
        ] {
            let face = ListedFace::from_info(&info(1, family, 400, fonts::Slant::Upright)).unwrap();
            assert_eq!(face.family_names(), [family, alias]);
        }
    }

    #[test]
    fn a_lazy_font_maps_once_on_first_read_and_counts_it() {
        let bytes = b"\x00\x01\x00\x00font bytes";
        let vmo = zx::Vmo::create(bytes.len() as u64).unwrap();
        vmo.write(bytes, 0).unwrap();
        let stats = Arc::new(LibraryStats::default());
        let font = LazyFont::new(1, Some(vmo), bytes.len(), stats.clone());
        assert!(!font.is_mapped());
        assert_eq!(font.as_ref(), bytes);
        assert_eq!(font.as_ref(), bytes);
        assert!(font.is_mapped());
        assert_eq!(stats.files_mapped.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn a_file_without_a_handle_reads_empty_and_is_not_counted() {
        let stats = Arc::new(LibraryStats::default());
        let font = LazyFont::new(1, None, 0, stats.clone());
        assert!(font.as_ref().is_empty());
        assert_eq!(stats.files_mapped.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn install_registers_every_face_and_shares_one_source_per_file() {
        let stats = Arc::new(LibraryStats::default());
        let file = Arc::new(LazyFont::new(5, None, 0, stats.clone()));
        let mut library = Library { stats, ..Default::default() };
        library.files.insert(5, file.clone());
        for (i, fam) in ["Noto Sans CJK SC", "Noto Sans CJK JP"].iter().enumerate() {
            let mut face =
                ListedFace::from_info(&info(5, fam, 400, fonts::Slant::Upright)).unwrap();
            face.font_index = i as u32;
            library.faces.push(face);
        }
        let mut db = fontdb::Database::new();
        assert_eq!(install(&mut db, &library).faces(), 2);
        assert_eq!(db.len(), 2);
        // Registration read nothing.
        assert!(!file.is_mapped());
        // The local, the library entry and one source per face: no copies.
        assert_eq!(Arc::strong_count(&file), 4, "one source shared by both faces");
    }

    fn library_of(assets: &[(u32, &[&str])]) -> Library {
        let stats = Arc::new(LibraryStats::default());
        let mut library = Library { stats: stats.clone(), ..Default::default() };
        for (asset, families) in assets {
            library.files.insert(*asset, Arc::new(LazyFont::new(*asset, None, 0, stats.clone())));
            for fam in *families {
                library.faces.push(
                    ListedFace::from_info(&info(*asset, fam, 400, fonts::Slant::Upright)).unwrap(),
                );
            }
        }
        library
    }

    #[test]
    fn an_update_adds_new_files_and_removes_gone_ones_only() {
        let mut db = fontdb::Database::new();
        let before = library_of(&[(1, &["Roboto"]), (2, &["Lobster", "Lobster Two"])]);
        let mut registered = install(&mut db, &before);
        assert_eq!(db.len(), 3);
        let roboto_id = registered.by_asset[&1][0];

        // Lobster's file removed, Pacifico's installed; Roboto untouched.
        let after = library_of(&[(1, &["Roboto"]), (3, &["Pacifico"])]);
        assert_eq!(apply_update(&mut db, &mut registered, &after), (1, 2));
        assert_eq!(db.len(), 2);
        assert_eq!(registered.by_asset[&1], [roboto_id], "an unchanged file keeps its faces");
        let families: Vec<String> = db.faces().map(|f| f.families[0].0.clone()).collect();
        assert!(
            families.contains(&"Pacifico".to_string())
                && !families.iter().any(|f| f.starts_with("Lobster"))
        );

        // A second identical update is a no-op.
        assert_eq!(apply_update(&mut db, &mut registered, &after), (0, 0));
    }

    #[test]
    fn a_resync_replaces_everything_the_library_registered_and_nothing_else() {
        let mut db = fontdb::Database::new();
        // A face the library did not register (a toolkit's embedded one).
        let own = db.push_face_info(face_info(
            &ListedFace::from_info(&info(99, "Open Sans", 400, fonts::Slant::Upright)).unwrap(),
            fontdb::Source::Binary(Arc::new(Vec::<u8>::new())),
        ));
        let mut registered = install(&mut db, &library_of(&[(1, &["Roboto"]), (2, &["Lobster"])]));
        // After a restart, asset 2 is a different file: a diff would keep it.
        let restarted = library_of(&[(1, &["Roboto"]), (2, &["Pacifico"])]);
        assert_eq!(
            apply_change(&mut db, &mut registered, &restarted, FontSetChange::Reconnected),
            (2, 2)
        );
        let families: Vec<String> = db.faces().map(|f| f.families[0].0.clone()).collect();
        assert!(
            families.contains(&"Pacifico".to_string())
                && !families.contains(&"Lobster".to_string())
        );
        assert!(db.face(own).is_some(), "faces from elsewhere survive");
    }
}
