// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! FIDL glue: `fuchsia.fonts.Provider` and `fuchsia.fonts.experimental.Provider`
//! over the pure [`crate::index::Index`] and [`crate::matcher`], and (K4d)
//! `camellia.fonts.Manager` over the mutable [`Collection`].
//!
//! Every response carries a duplicate of the **one** VMO the server opened for
//! that file at start-up (K4 §4.1), with `BASIC | READ | MAP` rights only.

use crate::catalog::Generic;
use crate::index::{FaceId, Slant};
use crate::matcher::{self, ListFilter, Query, StyleRequest};
use crate::store::Collection;
use fidl::endpoints::Proxy as _;
use fidl_camellia_fonts as ffonts;
use fidl_fuchsia_fonts as fonts;
use fidl_fuchsia_fonts_experimental as fonts_exp;
use fidl_fuchsia_intl::LocaleId;
use fidl_fuchsia_mem as fmem;
use fuchsia_async as fasync;
use fuchsia_inspect::{self as inspect, NumericProperty as _, Property as _};
use futures::TryStreamExt;
use std::cell::RefCell;

pub struct Counters {
    pub get_typeface: inspect::UintProperty,
    pub get_typeface_misses: inspect::UintProperty,
    pub list_typefaces: inspect::UintProperty,
    pub get_by_id: inspect::UintProperty,
    pub listeners: inspect::UintProperty,
    /// K4d.
    pub installs: inspect::UintProperty,
    pub install_refusals: inspect::UintProperty,
    pub removals: inspect::UintProperty,
    pub installed_files: inspect::UintProperty,
    /// Lazy coverage (charset.rs): faces walked so far, distinct sets, ranges.
    pub coverage_faces: inspect::UintProperty,
    pub coverage_sets: inspect::UintProperty,
    pub coverage_ranges: inspect::UintProperty,
}

impl Counters {
    pub fn new(node: &inspect::Node) -> Self {
        Self {
            get_typeface: node.create_uint("get_typeface_total", 0),
            get_typeface_misses: node.create_uint("get_typeface_misses_total", 0),
            list_typefaces: node.create_uint("list_typefaces_total", 0),
            get_by_id: node.create_uint("get_typeface_by_id_total", 0),
            listeners: node.create_uint("font_set_listeners", 0),
            installs: node.create_uint("installs_total", 0),
            install_refusals: node.create_uint("install_refusals_total", 0),
            removals: node.create_uint("removals_total", 0),
            installed_files: node.create_uint("installed_files", 0),
            coverage_faces: node.create_uint("coverage_faces_computed", 0),
            coverage_sets: node.create_uint("coverage_sets", 0),
            coverage_ranges: node.create_uint("coverage_ranges", 0),
        }
    }
}

pub struct Server {
    /// K4d: mutable, for `Install` and `Remove`. Borrowed only inside a
    /// request's synchronous handling, never across an await.
    pub state: RefCell<Collection>,
    pub counters: Counters,
    /// Told after every install and removal (`OnFontSetUpdated`).
    pub listeners: RefCell<Vec<fonts::FontSetEventListenerProxy>>,
    /// Runs `ListTypefacesIterator`s and listener notifications, which
    /// outlive the call that started them.
    pub tasks: fasync::Scope,
}

fn buffer(c: &Collection, face: FaceId) -> Option<fmem::Buffer> {
    let record = &c.index.face(face).record;
    let asset = c.assets.get(record.asset_id as usize)?.as_ref()?;
    let vmo = asset
        .vmo
        .duplicate_handle(zx::Rights::BASIC | zx::Rights::READ | zx::Rights::MAP)
        .map_err(|e| log::warn!("duplicating {}: {e:?}", asset.file_name))
        .ok()?;
    Some(fmem::Buffer { vmo, size: asset.size })
}

fn typeface_response(c: &Collection, face: Option<FaceId>) -> fonts::TypefaceResponse {
    let Some(face) = face else { return fonts::TypefaceResponse::default() };
    let record = &c.index.face(face).record;
    match buffer(c, face) {
        Some(buffer) => fonts::TypefaceResponse {
            buffer: Some(buffer),
            buffer_id: Some(record.asset_id),
            font_index: Some(record.font_index),
            ..Default::default()
        },
        None => fonts::TypefaceResponse::default(),
    }
}

fn typeface_info(c: &Collection, face: FaceId) -> fonts_exp::TypefaceInfo {
    let face_ref = c.index.face(face);
    let family = c.index.family(face_ref.family);
    let record = &face_ref.record;
    fonts_exp::TypefaceInfo {
        asset_id: Some(record.asset_id),
        font_index: Some(record.font_index),
        family: Some(fonts::FamilyName { name: family.name.clone() }),
        style: Some(to_style2(record.style)),
        languages: Some(family.languages.iter().map(|l| LocaleId { id: l.clone() }).collect()),
        generic_family: family.generic.map(to_generic),
        ..Default::default()
    }
}

impl Server {
    fn update_coverage_counters(&self) {
        let c = self.state.borrow();
        let computed = c.index.faces().iter().filter(|f| f.record.coverage.is_computed()).count();
        let (sets, ranges) = c.interner().stats();
        self.counters.coverage_faces.set(computed as u64);
        self.counters.coverage_sets.set(sets as u64);
        self.counters.coverage_ranges.set(ranges as u64);
        self.counters.installed_files.set(c.installed().len() as u64);
    }

    /// U6: after the installed set was swapped for another account's.
    pub fn after_font_set_change(&self) {
        self.update_coverage_counters();
        self.notify();
    }

    /// K4d: tell every client the set changed. Fire-and-forget per listener,
    /// so a slow or wedged client cannot hold up the `Manager` reply.
    fn notify(&self) {
        let mut listeners = self.listeners.borrow_mut();
        listeners.retain(|l| !l.is_closed());
        self.counters.listeners.set(listeners.len() as u64);
        for l in listeners.iter() {
            let call = l.on_font_set_updated(&fonts::FontSetUpdatedEvent::default());
            self.tasks.spawn_local(async move {
                let _ = call.await;
            });
        }
        log::info!("K4d: font set changed; told {} listener(s)", listeners.len());
    }

    pub async fn serve_manager(&self, mut stream: ffonts::ManagerRequestStream) {
        while let Ok(Some(request)) = stream.try_next().await {
            let result = match request {
                ffonts::ManagerRequest::Install { file_name, file, responder } => {
                    let bytes = if file.size > crate::store::MAX_INSTALL_BYTES {
                        Err(ffonts::InstallError::TooLarge)
                    } else {
                        file.vmo
                            .read_to_vec(0, file.size)
                            .map_err(|_| ffonts::InstallError::Invalid)
                    };
                    let outcome =
                        bytes.and_then(|b| self.state.borrow_mut().install(&file_name, &b));
                    match &outcome {
                        Ok(_) => {
                            self.counters.installs.add(1);
                            self.update_coverage_counters();
                            self.notify();
                        }
                        Err(e) => {
                            log::warn!("K4d: install of {file_name:?} refused: {e:?}");
                            self.counters.install_refusals.add(1);
                        }
                    }
                    responder.send(outcome.as_deref().map_err(|e| *e))
                }
                ffonts::ManagerRequest::Remove { file_name, responder } => {
                    let outcome = self.state.borrow_mut().remove(&file_name);
                    if outcome.is_ok() {
                        self.counters.removals.add(1);
                        self.update_coverage_counters();
                        self.notify();
                    }
                    responder.send(outcome)
                }
                ffonts::ManagerRequest::ListInstalled { responder } => {
                    responder.send(&self.state.borrow().installed())
                }
                ffonts::ManagerRequest::ListFamilies { responder } => {
                    let groups = self.state.borrow().family_groups();
                    // Coverage computed for the scripts shows up here.
                    self.update_coverage_counters();
                    responder.send(&groups)
                }
            };
            if let Err(e) = result {
                log::debug!("Manager reply: {e:?}");
            }
        }
    }

    pub async fn serve_provider(&self, mut stream: fonts::ProviderRequestStream) {
        loop {
            let request = match stream.try_next().await {
                Ok(Some(request)) => request,
                Ok(None) => return,
                Err(e) => {
                    log::debug!("Provider connection: {e:?}");
                    return;
                }
            };
            let result = match request {
                fonts::ProviderRequest::GetTypeface { request, responder } => {
                    self.counters.get_typeface.add(1);
                    let response = {
                        let c = self.state.borrow();
                        let face = matcher::match_typeface(&c.index, &to_query(&request));
                        if face.is_none() {
                            self.counters.get_typeface_misses.add(1);
                        }
                        typeface_response(&c, face)
                    };
                    self.update_coverage_counters();
                    responder.send(response)
                }
                fonts::ProviderRequest::GetFontFamilyInfo { family, responder } => {
                    let c = self.state.borrow();
                    let info = match c.index.family_id(&family.name) {
                        Some(id) => {
                            let family = c.index.family(id);
                            fonts::FontFamilyInfo {
                                name: Some(fonts::FamilyName { name: family.name.clone() }),
                                styles: Some(
                                    family
                                        .faces
                                        .iter()
                                        .map(|&f| to_style2(c.index.face(f).record.style))
                                        .collect(),
                                ),
                                ..Default::default()
                            }
                        }
                        None => fonts::FontFamilyInfo::default(),
                    };
                    responder.send(&info)
                }
                fonts::ProviderRequest::RegisterFontSetEventListener { listener, responder } => {
                    let mut listeners = self.listeners.borrow_mut();
                    listeners.retain(|l| !l.is_closed());
                    listeners.push(listener.into_proxy());
                    self.counters.listeners.set(listeners.len() as u64);
                    responder.send()
                }
                // Deprecated by the FIDL itself; nothing in Camellia calls them.
                fonts::ProviderRequest::GetFont { responder, .. } => responder.send(None),
                fonts::ProviderRequest::GetFamilyInfo { responder, .. } => responder.send(None),
            };
            if let Err(e) = result {
                log::debug!("Provider reply: {e:?}");
            }
        }
    }

    pub async fn serve_experimental(&self, mut stream: fonts_exp::ProviderRequestStream) {
        loop {
            let request = match stream.try_next().await {
                Ok(Some(request)) => request,
                Ok(None) => return,
                Err(e) => {
                    log::debug!("experimental.Provider connection: {e:?}");
                    return;
                }
            };
            let result = match request {
                fonts_exp::ProviderRequest::GetTypefaceById { id, responder } => {
                    self.counters.get_by_id.add(1);
                    // `id` is an asset id; answer the asset's first face, as
                    // the font index travels separately in `TypefaceInfo`.
                    let c = self.state.borrow();
                    let face = c.index.faces().iter().position(|f| f.record.asset_id == id);
                    match face {
                        None => responder.send(Err(fonts_exp::Error::NotFound)),
                        Some(face) => {
                            let response = typeface_response(&c, Some(face));
                            if response.buffer.is_some() {
                                responder.send(Ok(response))
                            } else {
                                responder.send(Err(fonts_exp::Error::Internal))
                            }
                        }
                    }
                }
                fonts_exp::ProviderRequest::ListTypefaces { request, iterator, responder } => {
                    self.counters.list_typefaces.add(1);
                    let pages: Vec<Vec<fonts_exp::TypefaceInfo>> = {
                        let c = self.state.borrow();
                        let faces = matcher::list_typefaces(&c.index, &to_filter(&request));
                        faces
                            .chunks(fonts_exp::MAX_TYPEFACE_RESULTS as usize)
                            .map(|chunk| chunk.iter().map(|&f| typeface_info(&c, f)).collect())
                            .collect()
                    };
                    self.update_coverage_counters();
                    self.tasks.spawn_local(serve_iterator(pages, iterator.into_stream()));
                    responder.send(Ok(()))
                }
                fonts_exp::ProviderRequest::GetTypefacesByFamily { family, responder } => {
                    let c = self.state.borrow();
                    match c.index.family_id(&family.name) {
                        None => responder.send(Err(fonts_exp::Error::NotFound)),
                        Some(id) => {
                            let results: Vec<_> = c
                                .index
                                .family(id)
                                .faces
                                .iter()
                                .take(fonts_exp::MAX_TYPEFACE_RESULTS as usize)
                                .map(|&f| typeface_info(&c, f))
                                .collect();
                            responder.send(Ok(&fonts_exp::TypefaceInfoResponse {
                                results: Some(results),
                                ..Default::default()
                            }))
                        }
                    }
                }
            };
            if let Err(e) = result {
                log::debug!("experimental.Provider reply: {e:?}");
            }
        }
    }
}

/// Hands out the pages, then empty pages forever, as the FIDL specifies.
async fn serve_iterator(
    pages: Vec<Vec<fonts_exp::TypefaceInfo>>,
    mut stream: fonts_exp::ListTypefacesIteratorRequestStream,
) {
    let mut pages = pages.into_iter();
    while let Ok(Some(fonts_exp::ListTypefacesIteratorRequest::GetNext { responder })) =
        stream.try_next().await
    {
        let results = pages.next().unwrap_or_default();
        let response =
            fonts_exp::TypefaceInfoResponse { results: Some(results), ..Default::default() };
        if responder.send(&response).is_err() {
            return;
        }
    }
}

fn from_slant(slant: fonts::Slant) -> Slant {
    match slant {
        fonts::Slant::Upright => Slant::Upright,
        fonts::Slant::Italic => Slant::Italic,
        fonts::Slant::Oblique => Slant::Oblique,
    }
}

fn to_slant(slant: Slant) -> fonts::Slant {
    match slant {
        Slant::Upright => fonts::Slant::Upright,
        Slant::Italic => fonts::Slant::Italic,
        Slant::Oblique => fonts::Slant::Oblique,
    }
}

fn from_width(width: fonts::Width) -> u16 {
    width.into_primitive() as u16
}

fn to_width(width: u16) -> fonts::Width {
    fonts::Width::from_primitive(width as u32).unwrap_or(fonts::Width::Normal)
}

fn to_style2(style: crate::index::Style) -> fonts::Style2 {
    fonts::Style2 {
        slant: Some(to_slant(style.slant)),
        weight: Some(style.weight),
        width: Some(to_width(style.width)),
        ..Default::default()
    }
}

fn from_generic(g: fonts::GenericFontFamily) -> Generic {
    match g {
        fonts::GenericFontFamily::Serif => Generic::Serif,
        fonts::GenericFontFamily::SansSerif => Generic::SansSerif,
        fonts::GenericFontFamily::Monospace => Generic::Monospace,
        fonts::GenericFontFamily::Cursive => Generic::Cursive,
        fonts::GenericFontFamily::Fantasy => Generic::Fantasy,
        fonts::GenericFontFamily::SystemUi => Generic::SystemUi,
        fonts::GenericFontFamily::Emoji => Generic::Emoji,
        fonts::GenericFontFamily::Math => Generic::Math,
        fonts::GenericFontFamily::Fangsong => Generic::Fangsong,
    }
}

pub(crate) fn to_generic(g: Generic) -> fonts::GenericFontFamily {
    match g {
        Generic::Serif => fonts::GenericFontFamily::Serif,
        Generic::SansSerif => fonts::GenericFontFamily::SansSerif,
        Generic::Monospace => fonts::GenericFontFamily::Monospace,
        Generic::Cursive => fonts::GenericFontFamily::Cursive,
        Generic::Fantasy => fonts::GenericFontFamily::Fantasy,
        Generic::SystemUi => fonts::GenericFontFamily::SystemUi,
        Generic::Emoji => fonts::GenericFontFamily::Emoji,
        Generic::Math => fonts::GenericFontFamily::Math,
        Generic::Fangsong => fonts::GenericFontFamily::Fangsong,
    }
}

pub fn to_query(request: &fonts::TypefaceRequest) -> Query {
    let flags = request.flags.unwrap_or(fonts::TypefaceRequestFlags::empty());
    let q = request.query.as_ref();
    let style = q.and_then(|q| q.style.as_ref());
    Query {
        family: q.and_then(|q| q.family.as_ref()).map(|f| f.name.clone()),
        style: StyleRequest {
            slant: style.and_then(|s| s.slant).map(from_slant),
            weight: style.and_then(|s| s.weight),
            width: style.and_then(|s| s.width).map(from_width),
        },
        languages: q
            .and_then(|q| q.languages.as_ref())
            .map(|ls| ls.iter().map(|l| l.id.clone()).collect())
            .unwrap_or_default(),
        code_points: q.and_then(|q| q.code_points.clone()).unwrap_or_default(),
        fallback_family: q.and_then(|q| q.fallback_family).map(from_generic),
        postscript_name: q.and_then(|q| q.postscript_name.clone()),
        full_name: q.and_then(|q| q.full_name.clone()),
        exact_family: flags.contains(fonts::TypefaceRequestFlags::EXACT_FAMILY),
        exact_style: flags.contains(fonts::TypefaceRequestFlags::EXACT_STYLE),
    }
}

pub fn to_filter(request: &fonts_exp::ListTypefacesRequest) -> ListFilter {
    let flags = request.flags.unwrap_or(fonts_exp::ListTypefacesFlags::empty());
    ListFilter {
        family: request.family.as_ref().map(|f| f.name.clone()),
        family_substring: flags
            .contains(fonts_exp::ListTypefacesFlags::MATCH_FAMILY_NAME_SUBSTRING),
        slant: request.slant.as_ref().map(|r| (from_slant(r.lower), from_slant(r.upper))),
        weight: request.weight.as_ref().map(|r| (r.lower, r.upper)),
        width: request.width.as_ref().map(|r| (from_width(r.lower), from_width(r.upper))),
        languages: request
            .languages
            .as_ref()
            .map(|ls| ls.iter().map(|l| l.id.clone()).collect())
            .unwrap_or_default(),
        code_points: request.code_points.clone().unwrap_or_default(),
        generic: request.generic_family.map(from_generic),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_k2_style_request_converts_to_the_expected_query() {
        let request = fonts::TypefaceRequest {
            query: Some(fonts::TypefaceQuery {
                family: Some(fonts::FamilyName { name: "Roboto".into() }),
                style: Some(fonts::Style2 { weight: Some(700), ..Default::default() }),
                code_points: Some(vec![0x4E2D]),
                fallback_family: Some(fonts::GenericFontFamily::SansSerif),
                ..Default::default()
            }),
            flags: Some(fonts::TypefaceRequestFlags::EXACT_STYLE),
            ..Default::default()
        };
        let q = to_query(&request);
        assert_eq!(q.family.as_deref(), Some("Roboto"));
        assert_eq!(q.style, StyleRequest { weight: Some(700), ..Default::default() });
        assert_eq!(q.code_points, [0x4E2D]);
        assert_eq!(q.fallback_family, Some(Generic::SansSerif));
        assert!(q.exact_style && !q.exact_family);
    }

    #[test]
    fn an_empty_request_is_an_empty_query() {
        let q = to_query(&fonts::TypefaceRequest::default());
        assert!(q.family.is_none() && q.code_points.is_empty() && !q.exact_family);
    }

    #[test]
    fn widths_round_trip_through_the_fidl_scale() {
        for w in 1..=9u16 {
            assert_eq!(from_width(to_width(w)), w);
        }
    }
}
