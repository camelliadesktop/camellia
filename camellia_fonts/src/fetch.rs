// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! The Fuchsia adapter: run a [`FontPlan`] against `fuchsia.fonts.Provider`.
//!
//! Every failure mode here is a `WARN` plus a skipped entry, never an error
//! and never a panic. A Camellia process that cannot reach the font provider
//! must still come up and render Latin from its embedded floor; losing CJK is
//! a degradation, not an outage.

use crate::LoadedFace;
use crate::cache::{FontCache, FontData};
use crate::plan::{FamilySpec, FontPlan};
use fidl_fuchsia_fonts as fonts;
use fuchsia_component::client::connect_to_protocol;

/// Connects to `fuchsia.fonts.Provider` and runs `plan` against it.
///
/// Returns an empty vector (after one `WARN`) if the capability is not routed
/// to this component, which is the intended behaviour when the manifest
/// declares it `availability: "optional"`.
pub async fn connect_and_fetch(plan: &FontPlan) -> Vec<LoadedFace> {
    let provider = match connect_to_protocol::<fonts::ProviderMarker>() {
        Ok(provider) => provider,
        Err(e) => {
            log::warn!(
                "camellia_fonts: fuchsia.fonts.Provider unavailable ({e:?}); \
                 continuing on embedded fonts (CJK/emoji will render as tofu)"
            );
            return Vec::new();
        }
    };
    fetch_all(&provider, plan).await
}

/// Runs `plan` against an already-connected provider.
///
/// One `GetTypeface` round-trip per plan entry, in order, deduped by
/// `buffer_id` so a file shared by two entries is read once. Traced as the
/// `camellia:fonts_fetch` duration and summarised at `INFO` on completion.
pub async fn fetch_all(provider: &fonts::ProviderProxy, plan: &FontPlan) -> Vec<LoadedFace> {
    fuchsia_trace::duration!("camellia", "fonts_fetch");
    let started_ns = zx::MonotonicInstant::get().into_nanos();

    let mut cache = FontCache::new();
    let mut faces = Vec::with_capacity(plan.families.len());
    for spec in &plan.families {
        match fetch_one(provider, spec, &mut cache).await {
            Ok(Some(face)) => faces.push(face),
            Ok(None) => {}
            // A FIDL transport error means the provider itself is gone -- the
            // capability is not routed, or the server crashed. The remaining
            // entries would fail identically, so stop after one warning rather
            // than logging the same thing once per plan entry.
            Err(e) => {
                log::warn!(
                    "camellia_fonts: fuchsia.fonts.Provider unusable at '{}' ({e:?}); \
                     abandoning the font plan and continuing on embedded fonts \
                     (CJK/emoji will render as tofu)",
                    spec.label
                );
                break;
            }
        }
    }

    let elapsed_ms = (zx::MonotonicInstant::get().into_nanos() - started_ns) / 1_000_000;
    log::info!(
        "camellia_fonts: fetched {}/{} typefaces ({} distinct buffer(s), {} KiB) in {} ms",
        faces.len(),
        plan.families.len(),
        cache.len(),
        cache.total_bytes() / 1024,
        elapsed_ms
    );
    faces
}

/// One plan entry. `Ok(None)` means the server had nothing to offer — a
/// degradation that is warned about here and then ignored.
async fn fetch_one(
    provider: &fonts::ProviderProxy,
    spec: &FamilySpec,
    cache: &mut FontCache,
) -> Result<Option<LoadedFace>, fidl::Error> {
    let response = provider.get_typeface(&spec.to_request()).await?;

    // An empty table is the documented "no matching typeface" answer.
    let Some(buffer) = response.buffer else {
        log::warn!("camellia_fonts: no typeface matched '{}'; continuing without it", spec.label);
        return Ok(None);
    };
    let buffer_id = response.buffer_id.unwrap_or_default();
    let font_index = response.font_index.unwrap_or_default();

    let data = match cache.get_or_try_insert_with(buffer_id, || read_buffer(&buffer, &spec.label)) {
        Ok(data) => data,
        Err(e) => {
            log::warn!(
                "camellia_fonts: getting the bytes for '{}' (buffer_id {buffer_id}) \
                 failed ({e:?}); continuing without it",
                spec.label
            );
            return Ok(None);
        }
    };

    log::debug!(
        "camellia_fonts: '{}' -> buffer_id {buffer_id}, font_index {font_index}, {} KiB",
        spec.label,
        data.len() / 1024
    );
    Ok(Some(LoadedFace { label: spec.label.clone(), data, font_index, buffer_id }))
}

/// Gets at the bytes of a `fuchsia.mem/Buffer`, by mapping where possible.
///
/// Mapping is what keeps this task inside its start-up budget and off the
/// heap; see [`FontData`] for the numbers. A copy is the fallback, so a VMO
/// the kernel refuses to map (resizable, or lacking `ZX_RIGHT_MAP`) still
/// yields a usable face instead of a missing one.
fn read_buffer(buffer: &fidl_fuchsia_mem::Buffer, label: &str) -> Result<FontData, zx::Status> {
    let len = usize::try_from(buffer.size).map_err(|_| zx::Status::OUT_OF_RANGE)?;
    match FontData::map_vmo(&buffer.vmo, len) {
        Ok(data) => Ok(data),
        Err(e) => {
            log::debug!(
                "camellia_fonts: mapping the VMO for '{label}' failed ({e:?}); copying instead"
            );
            Ok(FontData::from_vec(buffer.vmo.read_to_vec(0, buffer.size)?))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::{CJK_PROBE, EMOJI_PROBE, FamilySpec, plan_requests};
    use fidl::endpoints::create_proxy_and_stream;
    use futures::TryStreamExt;

    /// A three-entry stand-in for the shipped plan. These tests are about
    /// fetch mechanics -- order, dedup, degradation -- so they own their plan
    /// rather than tracking `FontPlan::v1`, whose contents `plan.rs` pins.
    fn probe_plan() -> FontPlan {
        FontPlan {
            families: vec![
                FamilySpec {
                    label: "sans-serif".to_string(),
                    family: Some("Roboto".to_string()),
                    code_points: Vec::new(),
                    fallback_family: None,
                    weight: None,
                },
                FamilySpec {
                    label: "cjk".to_string(),
                    family: None,
                    code_points: vec![CJK_PROBE],
                    fallback_family: None,
                    weight: None,
                },
                FamilySpec {
                    label: "emoji".to_string(),
                    family: None,
                    code_points: vec![EMOJI_PROBE],
                    fallback_family: None,
                    weight: None,
                },
            ],
        }
    }

    /// A minimal but structurally valid TrueType file: an offset table with
    /// zero tables. Enough for byte-level assertions without vendoring a font.
    fn tiny_ttf(marker: u8) -> Vec<u8> {
        let mut bytes = vec![0x00, 0x01, 0x00, 0x00, 0, 0, 0, 0, 0, 0, 0, 0];
        bytes.push(marker);
        bytes
    }

    fn buffer_from(bytes: &[u8]) -> fidl_fuchsia_mem::Buffer {
        let vmo = zx::Vmo::create(bytes.len() as u64).unwrap();
        vmo.write(bytes, 0).unwrap();
        fidl_fuchsia_mem::Buffer { vmo, size: bytes.len() as u64 }
    }

    /// Serves canned responses, one per incoming request, and records the
    /// requests it saw. `None` sends the empty "no match" table.
    async fn serve(
        stream: fonts::ProviderRequestStream,
        responses: Vec<Option<(Vec<u8>, u32, u32)>>,
    ) -> Vec<fonts::TypefaceRequest> {
        let mut seen = Vec::new();
        let mut responses = responses.into_iter();
        let mut stream = stream;
        while let Some(request) = stream.try_next().await.unwrap() {
            match request {
                fonts::ProviderRequest::GetTypeface { request, responder } => {
                    seen.push(request);
                    let canned = responses.next().flatten();
                    let response = match canned {
                        Some((bytes, buffer_id, font_index)) => fonts::TypefaceResponse {
                            buffer: Some(buffer_from(&bytes)),
                            buffer_id: Some(buffer_id),
                            font_index: Some(font_index),
                            ..Default::default()
                        },
                        None => fonts::TypefaceResponse::default(),
                    };
                    responder.send(response).unwrap();
                }
                other => panic!("unexpected request: {other:?}"),
            }
        }
        seen
    }

    #[fuchsia::test]
    async fn fetch_all_returns_the_served_bytes_in_plan_order() {
        let (proxy, stream) = create_proxy_and_stream::<fonts::ProviderMarker>();
        let sans = tiny_ttf(0x11);
        let cjk = tiny_ttf(0x22);
        let emoji = tiny_ttf(0x33);
        let server = serve(
            stream,
            vec![
                Some((sans.clone(), 1, 0)),
                Some((cjk.clone(), 2, 3)),
                Some((emoji.clone(), 3, 0)),
            ],
        );

        let plan = probe_plan();
        let (faces, seen) = futures::future::join(
            async {
                let faces = fetch_all(&proxy, &plan).await;
                drop(proxy);
                faces
            },
            server,
        )
        .await;

        assert_eq!(faces.len(), 3);
        assert_eq!(faces[0].label, "sans-serif");
        assert_eq!(faces[0].data.as_ref().as_ref(), &sans[..]);
        assert_eq!(faces[1].label, "cjk");
        assert_eq!(faces[1].data.as_ref().as_ref(), &cjk[..]);
        assert_eq!(faces[1].font_index, 3);
        assert_eq!(faces[2].label, "emoji");
        assert_eq!(faces[2].data.as_ref().as_ref(), &emoji[..]);

        // The wire requests are the ones the plan described.
        assert_eq!(seen.len(), 3);
        let cjk_query = seen[1].query.as_ref().unwrap();
        assert_eq!(cjk_query.code_points.as_deref(), Some(&[CJK_PROBE][..]));
        let emoji_query = seen[2].query.as_ref().unwrap();
        assert_eq!(emoji_query.code_points.as_deref(), Some(&[EMOJI_PROBE][..]));
    }

    #[fuchsia::test]
    async fn one_buffer_id_shared_by_two_entries_is_read_once() {
        let (proxy, stream) = create_proxy_and_stream::<fonts::ProviderMarker>();
        // The realistic case: the CJK and emoji probes both land in one file.
        let shared = tiny_ttf(0x44);
        let server = serve(
            stream,
            vec![
                Some((tiny_ttf(0x11), 1, 0)),
                Some((shared.clone(), 9, 2)),
                Some((shared.clone(), 9, 5)),
            ],
        );

        let plan = probe_plan();
        let (faces, _) = futures::future::join(
            async {
                let faces = fetch_all(&proxy, &plan).await;
                drop(proxy);
                faces
            },
            server,
        )
        .await;

        assert_eq!(faces.len(), 3);
        assert!(std::sync::Arc::ptr_eq(&faces[1].data, &faces[2].data));
        // The distinct font_index of each match survives the dedup.
        assert_eq!(faces[1].font_index, 2);
        assert_eq!(faces[2].font_index, 5);
    }

    #[fuchsia::test]
    async fn a_missing_family_is_skipped_and_later_entries_still_load() {
        let (proxy, stream) = create_proxy_and_stream::<fonts::ProviderMarker>();
        let emoji = tiny_ttf(0x33);
        let server = serve(
            stream,
            // Sans matches, CJK does not, emoji matches.
            vec![Some((tiny_ttf(0x11), 1, 0)), None, Some((emoji.clone(), 3, 0))],
        );

        let plan = probe_plan();
        let (faces, _) = futures::future::join(
            async {
                let faces = fetch_all(&proxy, &plan).await;
                drop(proxy);
                faces
            },
            server,
        )
        .await;

        let labels: Vec<&str> = faces.iter().map(|f| f.label.as_str()).collect();
        assert_eq!(labels, vec!["sans-serif", "emoji"]);
        assert_eq!(faces[1].data.as_ref().as_ref(), &emoji[..]);
    }

    #[fuchsia::test]
    async fn a_closed_provider_channel_degrades_to_an_empty_result() {
        let (proxy, stream) = create_proxy_and_stream::<fonts::ProviderMarker>();
        drop(stream);

        let faces = fetch_all(&proxy, &probe_plan()).await;
        assert!(faces.is_empty());
    }

    /// The shipped plan, end to end: every entry must issue exactly one
    /// request and yield exactly one face. This is what catches an entry added
    /// to `FontPlan::v1` that the fetch loop then silently drops.
    #[fuchsia::test]
    async fn the_shipped_plan_fetches_every_entry() {
        let (proxy, stream) = create_proxy_and_stream::<fonts::ProviderMarker>();
        let plan = FontPlan::default();
        let expected: Vec<String> = plan.families.iter().map(|spec| spec.label.clone()).collect();
        let responses =
            (0..plan.families.len()).map(|i| Some((tiny_ttf(i as u8), i as u32, 0))).collect();
        let server = serve(stream, responses);

        let (faces, seen) = futures::future::join(
            async {
                let faces = fetch_all(&proxy, &plan).await;
                drop(proxy);
                faces
            },
            server,
        )
        .await;

        let labels: Vec<String> = faces.iter().map(|f| f.label.clone()).collect();
        assert_eq!(labels, expected);
        assert_eq!(seen, plan_requests(&plan));
    }

    #[fuchsia::test]
    async fn a_provider_that_dies_mid_plan_keeps_what_it_already_served() {
        let (proxy, stream) = create_proxy_and_stream::<fonts::ProviderMarker>();
        let sans = tiny_ttf(0x11);
        let sans_for_server = sans.clone();
        // Serve the first entry, then drop the stream so the rest see a closed
        // channel. The whole plan must not be lost, and the failure must be
        // reported once rather than once per remaining entry.
        let server = async move {
            let mut stream = stream;
            if let Some(fonts::ProviderRequest::GetTypeface { responder, .. }) =
                stream.try_next().await.unwrap()
            {
                responder
                    .send(fonts::TypefaceResponse {
                        buffer: Some(buffer_from(&sans_for_server)),
                        buffer_id: Some(1),
                        font_index: Some(0),
                        ..Default::default()
                    })
                    .unwrap();
            }
        };

        let (faces, ()) = futures::future::join(fetch_all(&proxy, &probe_plan()), server).await;

        assert_eq!(faces.len(), 1);
        assert_eq!(faces[0].label, "sans-serif");
        assert_eq!(faces[0].data.as_ref().as_ref(), &sans[..]);
    }
}
