// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! K4a integration test: the real `camellia_font_server`, with its real
//! collection, in a test realm, driven over FIDL exactly as clients drive it.
//! Design doc §6.

use camellia_fonts::{FontData, FontPlan};
use cosmic_text::fontdb;
use cosmic_text::skrifa::{self, MetadataProvider};
use fidl_camellia_accounts as faccounts;
use fidl_camellia_fonts as ffonts;
use fidl_fuchsia_fonts as fonts;
use fidl_fuchsia_fonts_experimental as fonts_exp;
use fidl_fuchsia_io as fio;
use fuchsia_component::server::ServiceFs;
use fuchsia_component_test::{
    Capability, ChildOptions, LocalComponentHandles, RealmBuilder, RealmInstance, Ref, Route,
};
use futures::{StreamExt as _, TryStreamExt as _};
use serde::Deserialize;
use std::sync::Arc;

const SERVER_URL: &str = "camellia_font_server#meta/camellia_font_server.cm";
const CATALOG: &str = include_str!("../data/catalog.ron");

/// One word per script: the K4 probe's sample, now the acceptance set.
const SAMPLES: &[(&str, &str)] = &[
    ("Latin", "Camellia"),
    ("Greek", "Καμέλια"),
    ("Cyrillic", "Камелия"),
    ("Armenian", "Կամելիա"),
    ("Georgian", "კამელია"),
    ("Hebrew", "קמליה"),
    ("Arabic", "كاميليا"),
    ("Devanagari", "कमेलिया"),
    ("Bengali", "ক্যামেলিয়া"),
    ("Gujarati", "કેમેલિયા"),
    ("Gurmukhi", "ਕੈਮੇਲੀਆ"),
    ("Ol Chiki", "ᱥᱟᱱᱛᱟᱲᱤ"),
    ("Tamil", "கமேலியா"),
    ("Telugu", "కామెల్లియా"),
    ("Kannada", "ಕ್ಯಾಮೆಲಿಯಾ"),
    ("Malayalam", "കാമെലിയ"),
    ("Sinhala", "කැමෙලියා"),
    ("Thai", "คาเมลเลีย"),
    ("Lao", "ຄາເມລຍ"),
    ("Khmer", "កាមេលីយ៉ា"),
    ("Myanmar", "ကမ်မီလီယာ"),
    ("Ethiopic", "ካሜሊያ"),
    ("Han", "山茶花"),
    ("Kana", "ツバキ"),
    ("Hangul", "동백꽃"),
    ("Emoji", "🌺"),
    ("Symbols", "⌘⌥⇧"),
];

#[derive(Deserialize)]
struct Catalog {
    default_sans: String,
    starred: Vec<String>,
    families: Vec<Family>,
    fallback_chain: Vec<String>,
    #[serde(default)]
    groups: Vec<Group>,
}

#[derive(Deserialize)]
struct Group {
    name: String,
    members: Vec<String>,
}

#[derive(Deserialize)]
struct Family {
    name: String,
    #[serde(default)]
    aliases: Vec<String>,
}

/// U6: a stand-in accounts daemon. One admin account is logged in for good
/// (`SessionObserver`), and its fonts directory (`UserState`) is `fonts/`
/// in this component's own `data`.
async fn fake_accounts(handles: LocalComponentHandles) -> Result<(), anyhow::Error> {
    enum Incoming {
        Observer(faccounts::SessionObserverRequestStream),
        State(faccounts::UserStateRequestStream),
    }
    let data = handles.clone_from_namespace("data")?;
    let fonts_dir = fuchsia_fs::directory::create_directory(
        &data,
        "fonts",
        fio::PERM_READABLE | fio::PERM_WRITABLE,
    )
    .await?;
    let mut fs = ServiceFs::new();
    fs.dir("svc").add_fidl_service(Incoming::Observer).add_fidl_service(Incoming::State);
    fs.serve_connection(handles.outgoing_dir)?;
    fs.for_each_concurrent(None, |incoming| {
        let fonts_dir = Clone::clone(&fonts_dir);
        async move {
            match incoming {
                Incoming::Observer(mut stream) => {
                    let mut answered = false;
                    // The state never changes: later hanging gets park here
                    // until the connection goes.
                    let mut parked = Vec::new();
                    while let Ok(Some(request)) = stream.try_next().await {
                        if let faccounts::SessionObserverRequest::WatchState { responder } = request
                        {
                            if answered {
                                parked.push(responder);
                                continue;
                            }
                            answered = true;
                            let _ = responder.send(&faccounts::SessionStatus {
                                state: Some(faccounts::SessionState::Active),
                                account: Some(faccounts::AccountInfo {
                                    id: Some("test".into()),
                                    display_name: Some("Test".into()),
                                    role: Some(faccounts::Role::Admin),
                                    ..Default::default()
                                }),
                                ..Default::default()
                            });
                        }
                    }
                }
                Incoming::State(mut stream) => {
                    while let Ok(Some(request)) = stream.try_next().await {
                        if let faccounts::UserStateRequest::Open { directory, responder } = request
                        {
                            let _ = fonts_dir.clone(directory.into_channel().into());
                            let _ = responder.send(Ok(()));
                        }
                    }
                }
            }
        }
    })
    .await;
    Ok(())
}

async fn start() -> RealmInstance {
    let builder = RealmBuilder::new().await.unwrap();
    let server = builder.add_child("fonts", SERVER_URL, ChildOptions::new().eager()).await.unwrap();
    let accounts = builder
        .add_local_child("accounts", |h| Box::pin(fake_accounts(h)), ChildOptions::new())
        .await
        .unwrap();
    builder
        .add_route(
            Route::new()
                .capability(Capability::protocol::<faccounts::SessionObserverMarker>())
                .capability(Capability::protocol::<faccounts::UserStateMarker>())
                .from(&accounts)
                .to(&server),
        )
        .await
        .unwrap();
    builder
        .add_route(
            Route::new()
                .capability(Capability::storage("data").path("/data"))
                .from(Ref::parent())
                .to(&accounts),
        )
        .await
        .unwrap();
    builder
        .add_route(
            Route::new()
                .capability(Capability::protocol::<fonts::ProviderMarker>())
                .capability(Capability::protocol::<fonts_exp::ProviderMarker>())
                .capability(Capability::protocol::<ffonts::ManagerMarker>())
                .from(&server)
                .to(Ref::parent()),
        )
        .await
        .unwrap();
    builder
        .add_route(
            Route::new()
                .capability(Capability::dictionary("diagnostics"))
                .from(Ref::parent())
                .to(&server),
        )
        .await
        .unwrap();
    builder.build().await.unwrap()
}

/// The face a response points at, as a client would see it.
struct Served {
    family: String,
    postscript: String,
    size: u64,
    font_index: u32,
    weight: u16,
    coverage: Box<dyn Fn(u32) -> bool>,
    buffer_id: u32,
    koid: zx::Koid,
    rights: zx::Rights,
}

fn open(response: fonts::TypefaceResponse) -> Option<Served> {
    let buffer = response.buffer?;
    let index = response.font_index.unwrap_or(0);
    let info = buffer.vmo.basic_info().unwrap();
    let data = Arc::new(FontData::map_vmo(&buffer.vmo, buffer.size as usize).unwrap());
    let mut db = fontdb::Database::new();
    db.load_font_source(fontdb::Source::Binary(data.clone()));
    let face = db.faces().find(|f| f.index == index)?;
    let (family, weight) = (face.families[0].0.clone(), face.weight.0);
    let postscript = face.post_script_name.clone();
    let coverage = move |c: u32| {
        let bytes: &[u8] = (*data).as_ref();
        let font = skrifa::FontRef::from_index(bytes, index).unwrap();
        font.charmap().map(c).is_some()
    };
    Some(Served {
        family,
        postscript,
        size: buffer.size,
        font_index: index,
        weight,
        coverage: Box::new(coverage),
        buffer_id: response.buffer_id.unwrap(),
        koid: info.koid,
        rights: info.rights,
    })
}

fn code_point_request(text: &str) -> fonts::TypefaceRequest {
    let mut cps: Vec<u32> = text.chars().map(u32::from).collect();
    cps.sort_unstable();
    cps.dedup();
    fonts::TypefaceRequest {
        query: Some(fonts::TypefaceQuery {
            code_points: Some(cps),
            fallback_family: Some(fonts::GenericFontFamily::SansSerif),
            ..Default::default()
        }),
        ..Default::default()
    }
}

/// K4a acceptance: every script has a face that covers every code point.
#[fuchsia::test]
async fn every_script_resolves_to_a_covering_face() {
    let realm = start().await;
    let provider = realm.root.connect_to_protocol_at_exposed_dir::<fonts::ProviderProxy>().unwrap();
    let mut failures = Vec::new();
    for (script, text) in SAMPLES {
        let response = provider.get_typeface(&code_point_request(text)).await.unwrap();
        match open(response) {
            None => failures.push(format!("{script}: no face")),
            Some(served) => {
                let missing: Vec<char> =
                    text.chars().filter(|&c| !(served.coverage)(c as u32)).collect();
                log::info!("K4a|cov|{script}|{}|missing={missing:?}", served.family);
                if !missing.is_empty() {
                    failures.push(format!("{script}: {} lacks {missing:?}", served.family));
                }
            }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// Today's clients (K2's FontPlan) must get the families they got from the
/// platform server.
#[fuchsia::test]
async fn the_k2_plan_resolves_as_before() {
    let realm = start().await;
    let provider = realm.root.connect_to_protocol_at_exposed_dir::<fonts::ProviderProxy>().unwrap();
    for spec in FontPlan::v1().families {
        let served = open(provider.get_typeface(&spec.to_request()).await.unwrap())
            .unwrap_or_else(|| panic!("{}: no face", spec.label));
        log::info!(
            "K4a|k2|{}|{}|{}|{}|size={}|index={}",
            spec.label,
            served.family,
            served.weight,
            served.postscript,
            served.size,
            served.font_index
        );
        match spec.label.as_str() {
            "sans-serif" => assert_eq!((served.family.as_str(), served.weight), ("Roboto", 400)),
            "sans-serif-bold" => {
                assert_eq!((served.family.as_str(), served.weight), ("Roboto", 700))
            }
            "monospace" => assert_eq!(served.family, "Roboto Mono"),
            "cjk" => assert!(served.family.starts_with("Noto Sans CJK"), "{}", served.family),
            "emoji" => assert_eq!(served.family, "Noto Color Emoji"),
            other => panic!("unexpected plan entry {other}"),
        }
    }
}

/// One VMO per file: two answers from the same file carry the same object,
/// and only read rights.
#[fuchsia::test]
async fn one_vmo_object_per_font_file() {
    let realm = start().await;
    let provider = realm.root.connect_to_protocol_at_exposed_dir::<fonts::ProviderProxy>().unwrap();
    let request = fonts::TypefaceRequest {
        query: Some(fonts::TypefaceQuery {
            family: Some(fonts::FamilyName { name: "Noto Sans CJK JP".into() }),
            ..Default::default()
        }),
        ..Default::default()
    };
    let a = open(provider.get_typeface(&request).await.unwrap()).unwrap();
    let b = open(provider.get_typeface(&request).await.unwrap()).unwrap();
    assert_eq!(a.buffer_id, b.buffer_id);
    assert_eq!(a.koid, b.koid, "the server must hand out the same VMO, not a fresh one");
    assert!(!a.rights.contains(zx::Rights::WRITE));
    assert!(!a.rights.contains(zx::Rights::SET_PROPERTY));
    assert!(a.rights.contains(zx::Rights::READ | zx::Rights::MAP));
}

/// Every name the catalog uses is served, so the catalog cannot rot against
/// the files -- nor `camellia_fonts`'s companion table against the catalog.
#[fuchsia::test]
async fn every_catalog_name_is_served() {
    let catalog: Catalog = ron::from_str(CATALOG).unwrap();
    let realm = start().await;
    let provider = realm.root.connect_to_protocol_at_exposed_dir::<fonts::ProviderProxy>().unwrap();
    let mut names: Vec<&str> = vec![catalog.default_sans.as_str()];
    names.extend(catalog.starred.iter().map(String::as_str));
    names.extend(catalog.fallback_chain.iter().map(String::as_str));
    for family in &catalog.families {
        names.push(&family.name);
        names.extend(family.aliases.iter().map(String::as_str));
    }
    // K7b: every group and member.
    for group in &catalog.groups {
        names.push(&group.name);
        names.extend(group.members.iter().map(String::as_str));
    }
    // K6a: every companion a client may put first in fallback.
    for (family, list) in camellia_fonts::companions::COMPANIONS {
        names.push(family);
        names.extend(list.iter().map(|(_, companion)| *companion));
    }
    let mut missing = Vec::new();
    for name in names {
        let info = provider
            .get_font_family_info(&fonts::FamilyName { name: name.to_string() })
            .await
            .unwrap();
        if info.name.is_none() || info.styles.as_ref().is_none_or(|s| s.is_empty()) {
            missing.push(name);
        }
    }
    assert!(missing.is_empty(), "catalog names not served: {missing:?}");
}

/// The whole collection pages out, starred families first, and every listed
/// asset id fetches.
#[fuchsia::test]
async fn list_typefaces_pages_everything_starred_first() {
    let catalog: Catalog = ron::from_str(CATALOG).unwrap();
    let realm = start().await;
    let exp = realm.root.connect_to_protocol_at_exposed_dir::<fonts_exp::ProviderProxy>().unwrap();
    let (iterator, server_end) =
        fidl::endpoints::create_proxy::<fonts_exp::ListTypefacesIteratorMarker>();
    exp.list_typefaces(&fonts_exp::ListTypefacesRequest::default(), server_end)
        .await
        .unwrap()
        .unwrap();
    let mut all = Vec::new();
    let mut pages = 0;
    loop {
        let page = iterator.get_next().await.unwrap().results.unwrap_or_default();
        if page.is_empty() {
            break;
        }
        assert!(page.len() <= fonts_exp::MAX_TYPEFACE_RESULTS as usize);
        pages += 1;
        all.extend(page);
    }
    let families: Vec<String> =
        all.iter().map(|t| t.family.as_ref().unwrap().name.clone()).collect();
    log::info!("K4a|list|faces={}|pages={pages}", all.len());
    assert!(all.len() > 150, "the whole collection: {}", all.len());

    // Starred families, in catalog order, before anything else.
    let mut seen_unstarred = false;
    let mut starred_order = Vec::new();
    for family in &families {
        let starred = catalog.starred.contains(family);
        if starred {
            assert!(!seen_unstarred, "starred '{family}' listed after an unstarred family");
            if starred_order.last() != Some(family) {
                starred_order.push(family.clone());
            }
        } else {
            seen_unstarred = true;
        }
    }
    assert_eq!(starred_order, catalog.starred);

    // Every asset id answers, with a buffer.
    let mut ids: Vec<u32> = all.iter().map(|t| t.asset_id.unwrap()).collect();
    ids.sort_unstable();
    ids.dedup();
    for id in ids {
        let response = exp.get_typeface_by_id(id).await.unwrap().unwrap();
        assert!(response.buffer.is_some(), "asset {id}");
    }
    assert!(matches!(
        exp.get_typeface_by_id(u32::MAX).await.unwrap(),
        Err(fonts_exp::Error::NotFound)
    ));
}

/// K4b acceptance: the production client path -- `camellia_fonts` lists the
/// collection, fetches one handle per file and installs every face lazily --
/// then cosmic-text, with its own fallback, shapes every script with no
/// notdef. The WM and both runtimes install through this same function into
/// this same cosmic-text, so this covers SSD and CSD text alike.
#[fuchsia::test]
async fn the_client_library_shapes_every_script() {
    use cosmic_text::{Attrs, Buffer, Family, FontSystem, Metrics, Shaping};
    use std::sync::atomic::Ordering;

    let realm = start().await;
    let exp = realm.root.connect_to_protocol_at_exposed_dir::<fonts_exp::ProviderProxy>().unwrap();
    let library = camellia_fonts::fetch_library(&exp).await.unwrap();
    let mut db = fontdb::Database::new();
    let installed = camellia_fonts::install(&mut db, &library).faces();
    assert_eq!(installed, library.faces.len());
    assert_eq!(library.stats.files_mapped.load(Ordering::Relaxed), 0, "installing reads nothing");
    db.set_sans_serif_family("Roboto");
    let mut fs = FontSystem::new_with_locale_and_db("en-US".to_string(), db);

    let mut failures = Vec::new();
    for (script, text) in SAMPLES {
        let mut buffer = Buffer::new(&mut fs, Metrics::new(14.0, 20.0));
        buffer.set_size(Some(2000.0), Some(100.0));
        buffer.set_text(text, &Attrs::new().family(Family::SansSerif), Shaping::Advanced, None);
        buffer.shape_until_scroll(&mut fs, false);
        let (mut glyphs, mut notdef, mut families) = (0, 0, Vec::<String>::new());
        for run in buffer.layout_runs() {
            for g in run.glyphs {
                glyphs += 1;
                if g.glyph_id == 0 {
                    notdef += 1;
                }
                if let Some(face) = fs.db().face(g.font_id) {
                    let name = face.families[0].0.clone();
                    if !families.contains(&name) {
                        families.push(name);
                    }
                }
            }
        }
        log::info!(
            "K4b|shape|{script}|glyphs={glyphs}|notdef={notdef}|faces=[{}]|mapped={}",
            families.join(", "),
            library.stats.files_mapped.load(Ordering::Relaxed)
        );
        if glyphs == 0 || notdef > 0 {
            failures
                .push(format!("{script}: {notdef}/{glyphs} notdef via [{}]", families.join(", ")));
        }
    }
    let mapped = library.stats.files_mapped.load(Ordering::Relaxed);
    log::info!(
        "K4b|files={}|faces={}|files_mapped={mapped}",
        library.files.len(),
        library.faces.len()
    );
    assert!(failures.is_empty(), "{failures:#?}");
    assert!(mapped < library.files.len(), "every file mapped ({mapped}): laziness lost");

    // K8: the familiar names a document asks for reach their stand-ins.
    for (asked, served) in [
        ("Arial", "Arimo"),
        ("Times New Roman", "Tinos"),
        ("Courier New", "Cousine"),
        ("Inter", "Inter Variable"),
    ] {
        let mut buffer = Buffer::new(&mut fs, Metrics::new(14.0, 20.0));
        buffer.set_text(
            "Camellia",
            &Attrs::new().family(Family::Name(asked)),
            Shaping::Advanced,
            None,
        );
        buffer.shape_until_scroll(&mut fs, false);
        for run in buffer.layout_runs() {
            for g in run.glyphs {
                let family = fs.db().face(g.font_id).map(|f| f.families[0].0.clone());
                assert_eq!(family.as_deref(), Some(served), "'{asked}' shaped in {family:?}");
            }
        }
    }
}

/// U6: the server learns of the (fake) logged-in account just after it
/// starts; until then an install answers `STORAGE`. A garbage install is the
/// probe: `INVALID` once there is somewhere to put fonts, and nothing stored.
async fn wait_for_account(manager: &ffonts::ManagerProxy) {
    for _ in 0..100 {
        match manager.install("probe.ttf", buffer_of(b"not a font")).await.unwrap() {
            Err(ffonts::InstallError::Storage) => {
                fuchsia_async::Timer::new(fuchsia_async::MonotonicDuration::from_millis(50)).await
            }
            _ => return,
        }
    }
    panic!("the font server never learned of the logged-in account");
}

fn buffer_of(bytes: &[u8]) -> fidl_fuchsia_mem::Buffer {
    let vmo = zx::Vmo::create(bytes.len() as u64).unwrap();
    vmo.write(bytes, 0).unwrap();
    fidl_fuchsia_mem::Buffer { vmo, size: bytes.len() as u64 }
}

fn family_request(name: &str) -> fonts::TypefaceRequest {
    fonts::TypefaceRequest {
        query: Some(fonts::TypefaceQuery {
            family: Some(fonts::FamilyName { name: name.into() }),
            ..Default::default()
        }),
        flags: Some(fonts::TypefaceRequestFlags::EXACT_FAMILY),
        ..Default::default()
    }
}

/// K6b/K6c: Plex Sans, Plex Mono and Noto Sans are complete -- every weight
/// cosmic-text can ask for has its own upright and italic face. That matters because
/// cosmic-text takes the requested family only at an *exact* weight (any
/// other falls to another family) and slants an upright face when no italic
/// of that weight exists.
#[fuchsia::test]
async fn complete_static_families_have_every_weight_upright_and_italic() {
    const PLEX: &[u16] = &[100, 200, 300, 400, 450, 500, 600, 700];
    const NOTO: &[u16] = &[100, 200, 300, 400, 500, 600, 700, 800, 900];
    let realm = start().await;
    let provider = realm.root.connect_to_protocol_at_exposed_dir::<fonts::ProviderProxy>().unwrap();
    let mut wrong = Vec::new();
    // Fira Sans and Lato declare Thin and ExtraLight at 250 and 275.
    const FIRA_LATO: &[u16] = &[250, 275, 300, 400, 500, 600, 700, 800, 900];
    // K6c: Noto Sans too -- it is also cosmic-text's common fallback. K7a:
    // the static families of the default library.
    for (family, weights) in [
        ("IBM Plex Sans", PLEX),
        ("IBM Plex Mono", PLEX),
        ("IBM Plex Serif", PLEX),
        ("Noto Sans", NOTO),
        ("Noto Serif", NOTO),
        ("Fira Sans", FIRA_LATO),
        ("Lato", FIRA_LATO),
    ] {
        for &weight in weights {
            for slant in [fonts::Slant::Upright, fonts::Slant::Italic] {
                let mut request = family_request(family);
                request.query.as_mut().unwrap().style = Some(fonts::Style2 {
                    weight: Some(weight),
                    slant: Some(slant),
                    ..Default::default()
                });
                let served = open(provider.get_typeface(&request).await.unwrap());
                let ok = served.as_ref().is_some_and(|s| {
                    s.family == family
                        && s.weight == weight
                        && s.postscript.contains("Italic") == (slant == fonts::Slant::Italic)
                });
                if !ok {
                    wrong.push(format!(
                        "{family} {weight} {slant:?} -> {:?}",
                        served.map(|s| (s.postscript, s.weight))
                    ));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// K6c/K7a: a variable family is one file per style. Through the production client
/// path (lazy library install, cosmic-text), a request for any weight must
/// stay in "Inter Variable" -- cosmic-text accepts a variable face whose
/// `wght` axis covers the weight -- and must render at that weight: more ink
/// at every step from 200 to 900. "Inter" (the catalog alias) is not a client
/// name, so this asks by the file's own.
#[fuchsia::test]
async fn variable_families_render_every_weight_from_one_file() {
    use cosmic_text::{Attrs, Buffer, Family, FontSystem, Metrics, Shaping, SwashCache, Weight};

    let realm = start().await;
    let exp = realm.root.connect_to_protocol_at_exposed_dir::<fonts_exp::ProviderProxy>().unwrap();
    let library = camellia_fonts::fetch_library(&exp).await.unwrap();
    let mut db = fontdb::Database::new();
    camellia_fonts::install(&mut db, &library);
    let mut fs = FontSystem::new_with_locale_and_db("en-US".to_string(), db);
    let mut swash = SwashCache::new();

    // (family, weights inside its `wght` axis). K7a: every variable family
    // of the default library, including defaults that are not 400 (Source
    // Sans 3 and Source Code Pro at 200, Fira Code at 300) and Cantarell's
    // CFF2 outlines.
    let families: &[(&str, &[u16])] = &[
        ("Inter Variable", &[200, 400, 600, 900]),
        ("JetBrains Mono", &[200, 400, 600, 800]),
        ("Fira Code", &[300, 400, 500, 700]),
        ("Source Code Pro", &[200, 400, 600, 900]),
        ("Cascadia Code", &[200, 400, 600, 700]),
        ("Source Sans 3", &[200, 400, 600, 900]),
        ("Cantarell", &[200, 400, 600, 800]),
        ("Source Serif 4", &[200, 400, 600, 900]),
        ("Literata", &[200, 400, 600, 900]),
    ];
    let mut failures = Vec::new();
    for &(name, weights) in families {
        let mut ink = Vec::new();
        for &weight in weights {
            let mut buffer = Buffer::new(&mut fs, Metrics::new(32.0, 40.0));
            buffer.set_size(Some(2000.0), Some(100.0));
            let attrs = Attrs::new().family(Family::Name(name)).weight(Weight(weight));
            buffer.set_text("Hamburgefonstiv", &attrs, Shaping::Advanced, None);
            buffer.shape_until_scroll(&mut fs, false);
            let mut total = 0u64;
            let mut keys = Vec::new();
            let mut left = false;
            for run in buffer.layout_runs() {
                for glyph in run.glyphs {
                    let family = fs.db().face(glyph.font_id).map(|f| f.families[0].0.clone());
                    left |= family.as_deref() != Some(name);
                    keys.push(glyph.physical((0.0, 0.0), 1.0).cache_key);
                }
            }
            for key in keys {
                if let Some(image) = swash.get_image(&mut fs, key).as_ref() {
                    total += image.data.iter().map(|&a| u64::from(a)).sum::<u64>();
                }
            }
            log::info!("K7a|variable|{name}|weight={weight}|ink={total}|left={left}");
            if left {
                failures.push(format!("{name} {weight}: left the family"));
            }
            ink.push((weight, total));
        }
        if !ink.windows(2).all(|w| w[1].1 > w[0].1) {
            failures.push(format!("{name}: ink does not grow with weight: {ink:?}"));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// K11: stem darkening, in the real fonts. Text gains the same share of ink
/// at every size, moves nowhere and keeps its advances; an emoji, which is not
/// darkened, is the same picture in the same place.
#[fuchsia::test]
async fn stem_darkening_adds_ink_and_moves_nothing() {
    use cosmic_text::{
        Attrs, Buffer, CacheKeyFlags, Family, FontSystem, Metrics, Shaping, SwashCache, Weight,
    };

    let realm = start().await;
    let exp = realm.root.connect_to_protocol_at_exposed_dir::<fonts_exp::ProviderProxy>().unwrap();
    let library = camellia_fonts::fetch_library(&exp).await.unwrap();
    let mut db = fontdb::Database::new();
    camellia_fonts::install(&mut db, &library);
    let mut fs = FontSystem::new_with_locale_and_db("en-US".to_string(), db);

    struct Drawn {
        width: f32,
        ink: f64,
        /// Meaningful for masks (one byte a pixel), not for an emoji.
        middle: (f64, f64),
        images: Vec<(i32, i32, Vec<u8>)>,
    }
    let mut draw = |text: &str, px: f32, flags: CacheKeyFlags| {
        let mut swash = SwashCache::new();
        let mut buffer = Buffer::new(&mut fs, Metrics::new(px, px * 1.4));
        let attrs = Attrs::new()
            .family(Family::Name("IBM Plex Sans"))
            .weight(Weight(400))
            .cache_key_flags(flags);
        buffer.set_text(text, &attrs, Shaping::Advanced, None);
        buffer.shape_until_scroll(&mut fs, false);
        let mut drawn = Drawn { width: 0.0, ink: 0.0, middle: (0.0, 0.0), images: Vec::new() };
        let mut keys = Vec::new();
        for run in buffer.layout_runs() {
            drawn.width = run.line_w;
            keys.extend(run.glyphs.iter().map(|g| g.physical((0.0, 0.0), 1.0)));
        }
        for glyph in keys {
            let Some(image) = swash.get_image(&mut fs, glyph.cache_key).as_ref() else { continue };
            let place = image.placement;
            for (i, &v) in image.data.iter().enumerate() {
                let (col, row) = (i as i32 % place.width as i32, i as i32 / place.width as i32);
                drawn.ink += f64::from(v);
                drawn.middle.0 += f64::from(v) * f64::from(glyph.x + place.left + col);
                drawn.middle.1 += f64::from(v) * f64::from(place.top - row);
            }
            drawn.images.push((place.left, place.top, image.data.clone()));
        }
        drawn.middle = (drawn.middle.0 / drawn.ink, drawn.middle.1 / drawn.ink);
        drawn
    };

    let plain = CacheKeyFlags::for_rendering(false, false);
    let darkened = CacheKeyFlags::for_rendering(false, true);
    for px in [14.0, 19.0, 28.0, 40.0] {
        let text = "The quick brown fox jumps over the lazy dog 0123456789";
        let (a, b) = (draw(text, px, plain), draw(text, px, darkened));
        let growth = b.ink / a.ink - 1.0;
        log::info!("K11|{px}|growth={growth:.3}");
        assert!((0.15..0.21).contains(&growth), "{px}: {growth}");
        assert_eq!(a.width, b.width, "{px}");
        let (a, b) = (draw("o", px, plain).middle, draw("o", px, darkened).middle);
        assert!((a.0 - b.0).abs() < 0.05 && (a.1 - b.1).abs() < 0.05, "{px}: {a:?} {b:?}");
    }
    let (a, b) = (draw("\u{1f33a}", 19.0, plain), draw("\u{1f33a}", 19.0, darkened));
    assert!(a.ink > 0.0, "the emoji is drawn");
    assert_eq!(a.images, b.images, "an emoji is neither darkened nor moved");
    // Hinted text is upstream's, whatever the darkening setting.
    assert_eq!(CacheKeyFlags::for_rendering(true, true), CacheKeyFlags::empty());
}

/// K11: the light text table: nothing for dark text or without the flag, both
/// ends fixed, never decreasing, lifting more the lighter the text -- and
/// fading out towards mid-grey, so that greys near it do not jump in weight.
#[fuchsia::test]
fn light_text_is_lifted_smoothly_from_mid_grey() {
    use cosmic_text::{CacheKeyFlags, Color, light_text_coverage};

    let flags = CacheKeyFlags::for_rendering(false, true);
    let plain = CacheKeyFlags::for_rendering(false, false);
    assert!(light_text_coverage(plain, Color::rgb(255, 255, 255)).is_none());
    let mut before = 128u8;
    for grey in 0..=255u8 {
        let table = light_text_coverage(flags, Color::rgb(grey, grey, grey));
        if grey <= 128 {
            assert!(table.is_none(), "{grey} is not light");
        }
        let half = table.map_or(128, |t| t[128]);
        assert!(half >= before && half - before <= 2, "{grey}: from {before} to {half}");
        before = half;
        if let Some(t) = table {
            assert_eq!((t[0], t[255]), (0, 255), "{grey}");
            assert!(t.windows(2).all(|w| w[0] <= w[1]), "{grey}");
        }
    }
    assert!((150..165).contains(&before), "white at half coverage: {before}");
    // Red and blue differ in luminance: the caller must not exchange them.
    let of = |r, g, b| light_text_coverage(flags, Color::rgb(r, g, b)).map(|t| t[128]);
    assert_ne!(of(255, 160, 40), of(40, 160, 255));
}

/// N5: every language Settings offers draws its own name, at each weight the
/// interface uses, with no tofu and in no serif font; and a script's text
/// stays in the family chosen for it, at its nearest weight, with the Han
/// shapes of the language. The font system is built as the WM and every app
/// build theirs.
#[fuchsia::test]
async fn every_offered_language_is_drawn_in_its_family_at_every_weight() {
    use cosmic_text::{Attrs, Buffer, Family, FontSystem, Metrics, Shaping, Weight};

    // (language, text, family, its weights at 400, 500, 600, 700).
    const EXPECTED: &[(&str, &str, &str, [u16; 4])] = &[
        ("en-US", "Camellia", "IBM Plex Sans", [400, 500, 600, 700]),
        ("el", "Καμέλια", "IBM Plex Sans", [400, 500, 600, 700]),
        ("ar", "كاميليا", "IBM Plex Sans Arabic", [400, 500, 600, 700]),
        ("hi", "कमेलिया", "IBM Plex Sans Devanagari", [400, 500, 600, 700]),
        ("ja", "設定言語", "IBM Plex Sans JP", [400, 400, 700, 700]),
        ("ko", "동백꽃", "IBM Plex Sans KR", [400, 400, 700, 700]),
        ("zh-Hans", "语言设置", "IBM Plex Sans SC", [400, 400, 700, 700]),
        ("zh-Hant", "語言設定", "IBM Plex Sans TC", [400, 400, 700, 700]),
        ("zh-TW", "語言設定", "IBM Plex Sans TC", [400, 400, 700, 700]),
        ("yue-Hant", "語言設定", "IBM Plex Sans TC", [400, 400, 700, 700]),
        ("ka", "კამელია", "Noto Sans Georgian", [400, 400, 400, 400]),
        ("pa", "ਕੈਮੇਲੀਆ", "Noto Sans Gurmukhi", [400, 400, 700, 700]),
        ("sat", "ᱥᱟᱱᱛᱟᱲᱤ", "Noto Sans Ol Chiki", [400, 400, 700, 700]),
    ];
    const WEIGHTS: [u16; 4] = [400, 500, 600, 700];

    // The rows of the Settings app's table: `("el", "Ελληνικά", "Greek"),`.
    let offered: Vec<(&str, &str)> = include_str!("../../camellia_settings_app/src/languages.rs")
        .lines()
        .filter_map(|l| l.strip_prefix("    (\"")?.strip_suffix("\"),"))
        .filter_map(|l| {
            let mut columns = l.split("\", \"");
            Some((columns.next()?, columns.next()?))
        })
        .collect();
    assert!(offered.len() > 70, "the table's rows were not found: {}", offered.len());

    let realm = start().await;
    let exp = realm.root.connect_to_protocol_at_exposed_dir::<fonts_exp::ProviderProxy>().unwrap();
    let library = camellia_fonts::fetch_library(&exp).await.unwrap();
    let mut db = fontdb::Database::new();
    camellia_fonts::install(&mut db, &library);
    let interface = camellia_fonts::DEFAULT_INTERFACE_FAMILY;
    // One system per language, around the one database.
    let system = |language: &str| {
        FontSystem::new_with_locale_and_db_and_fallback(
            language.to_string(),
            db.clone(),
            camellia_fonts::CompanionFallback::for_interface(Some(interface)),
        )
    };
    // The distinct (family, weight) that drew `text`, and its tofu.
    let draw = |fs: &mut FontSystem, text: &str, weight: u16| {
        let mut buffer = Buffer::new(fs, Metrics::new(14.0, 20.0));
        let attrs = Attrs::new().family(Family::Name(interface)).weight(Weight(weight));
        buffer.set_text(text, &attrs, Shaping::Advanced, None);
        buffer.shape_until_scroll(fs, false);
        let (mut faces, mut notdef) = (Vec::<(String, u16)>::new(), 0);
        for glyph in buffer.layout_runs().flat_map(|run| run.glyphs.iter()) {
            notdef += usize::from(glyph.glyph_id == 0);
            let face = fs.db().face(glyph.font_id).unwrap();
            let used = (face.families[0].0.clone(), face.weight.0);
            if !faces.contains(&used) {
                faces.push(used);
            }
        }
        (faces, notdef)
    };

    let mut failures = Vec::new();
    for &(language, own) in &offered {
        let mut fs = system(language);
        for weight in WEIGHTS {
            let (faces, notdef) = draw(&mut fs, own, weight);
            let serif = faces.iter().any(|(family, _)| family.contains("Serif"));
            if notdef > 0 || faces.is_empty() || serif {
                failures.push(format!("{language} {weight}: {notdef} tofu, {faces:?}"));
            }
        }
    }
    for &(language, text, family, weights) in EXPECTED {
        let mut fs = system(language);
        for (asked, wanted) in WEIGHTS.into_iter().zip(weights) {
            let (faces, notdef) = draw(&mut fs, text, asked);
            if notdef > 0 || faces != [(family.to_string(), wanted)] {
                failures.push(format!("{language} {asked}: {notdef} tofu, {faces:?}"));
            }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// K7b: `ListFamilies` folds the catalog's groups, measures scripts and
/// carries the starred defaults.
#[fuchsia::test]
async fn families_are_grouped_with_their_scripts_and_default_stars() {
    let realm = start().await;
    let manager = realm.root.connect_to_protocol_at_exposed_dir::<ffonts::ManagerProxy>().unwrap();
    let groups = manager.list_families().await.unwrap();
    let find = |name: &str| groups.iter().find(|g| g.name.as_deref() == Some(name));
    let scripts = |name: &str| find(name).and_then(|g| g.scripts.clone()).unwrap_or_default();
    for g in &groups {
        log::info!(
            "K7b|group|{}|members={}|scripts={}|starred={:?}",
            g.name.as_deref().unwrap_or("?"),
            g.members.as_ref().map_or(0, Vec::len),
            g.scripts.as_ref().map(|s| s.join(" ")).unwrap_or_default(),
            g.starred
        );
    }

    // Members are folded in, never listed on their own.
    let plex = find("IBM Plex Sans").expect("IBM Plex Sans");
    assert_eq!(plex.members.as_ref().unwrap().len(), 9);
    for member in
        ["IBM Plex Sans Arabic", "IBM Plex Sans KR", "Noto Sans Armenian", "Noto Sans CJK JP"]
    {
        assert!(find(member).is_none(), "{member} listed on its own");
    }
    // Scripts are measured over the members.
    for script in [
        "Latin",
        "Greek",
        "Cyrillic",
        "Arabic",
        "Hebrew",
        "Devanagari",
        "Thai",
        "Chinese",
        "Japanese",
        "Korean",
    ] {
        assert!(scripts("IBM Plex Sans").iter().any(|s| s == script), "Plex lacks {script}");
    }
    assert!(!scripts("IBM Plex Sans").iter().any(|s| s == "Armenian"));
    assert!(scripts("Noto Sans").iter().any(|s| s == "Armenian"));
    assert!(scripts("IBM Plex Mono").iter().all(|s| s != "Greek"), "Plex Mono has no Greek");
    assert_eq!(find("JetBrains Mono").unwrap().generic, Some(fonts::GenericFontFamily::Monospace));
    assert_eq!(find("Literata").unwrap().generic, Some(fonts::GenericFontFamily::Serif));

    // The starred defaults lead, in the catalog's order.
    let starred: Vec<&str> = groups
        .iter()
        .filter(|g| g.starred == Some(true))
        .filter_map(|g| g.name.as_deref())
        .collect();
    assert_eq!(
        starred,
        ["IBM Plex Sans", "Noto Sans", "Inter Variable", "JetBrains Mono", "IBM Plex Mono"]
    );

    // K8: the curated collection -- these were removed, these kept.
    for gone in [
        "Droid Sans",
        "Droid Serif",
        "Droid Sans Mono",
        "NanumGothic",
        "MotoyaLCedar",
        "Alegreya Sans SC",
        "Cutive Mono",
        "Quintessential",
        "Short Stack",
    ] {
        assert!(find(gone).is_none(), "{gone} is still served");
    }
    for kept in [
        "Arimo",
        "Tinos",
        "Cousine",
        "Roboto Condensed",
        "Roboto Slab",
        "Roboto Mono",
        "Material Icons",
    ] {
        assert!(find(kept).is_some(), "{kept} is missing");
    }
    // Families whose scripts give no preview carry their own.
    assert!(
        find("Noto Color Emoji")
            .and_then(|g| g.sample.as_deref())
            .is_some_and(|s| s.contains('😀'))
    );
    assert!(
        find("Material Icons")
            .and_then(|g| g.sample.as_deref())
            .is_some_and(|s| s.contains("home"))
    );
    assert!(find("Lato").unwrap().sample.is_none());
    assert_eq!(groups.first().and_then(|g| g.name.as_deref()), Some("IBM Plex Sans"));
}

/// K4d: install, serve, list, notify, remove -- over FIDL, against the real
/// server.
#[fuchsia::test]
async fn an_installed_font_is_served_listed_announced_and_removable() {
    let realm = start().await;
    let provider = realm.root.connect_to_protocol_at_exposed_dir::<fonts::ProviderProxy>().unwrap();
    let exp = realm.root.connect_to_protocol_at_exposed_dir::<fonts_exp::ProviderProxy>().unwrap();
    let manager = realm.root.connect_to_protocol_at_exposed_dir::<ffonts::ManagerProxy>().unwrap();
    wait_for_account(&manager).await;

    // A client listening for changes, as every Camellia client does.
    let (listener, mut events) =
        fidl::endpoints::create_request_stream::<fonts::FontSetEventListenerMarker>();
    provider.register_font_set_event_listener(listener).await.unwrap();

    assert!(open(provider.get_typeface(&family_request("Lobster")).await.unwrap()).is_none());

    let bytes = std::fs::read("/pkg/data/testdata/Lobster-Regular.ttf").unwrap();
    let families =
        manager.install("Lobster-Regular.ttf", buffer_of(&bytes)).await.unwrap().unwrap();
    assert_eq!(families, ["Lobster"]);

    // Every listener is told, once.
    match events.next().await {
        Some(Ok(fonts::FontSetEventListenerRequest::OnFontSetUpdated { responder, .. })) => {
            responder.send().unwrap()
        }
        other => panic!("expected OnFontSetUpdated, got {other:?}"),
    }

    let served = open(provider.get_typeface(&family_request("Lobster")).await.unwrap())
        .expect("the installed family is served");
    assert_eq!(served.family, "Lobster");
    let installed = manager.list_installed().await.unwrap();
    assert_eq!(installed.len(), 1);
    assert_eq!(installed[0].file_name, "Lobster-Regular.ttf");

    // And listed, so a client's library sees it.
    let library = camellia_fonts::fetch_library(&exp).await.unwrap();
    assert!(library.faces.iter().any(|f| f.family == "Lobster"));

    manager.remove("Lobster-Regular.ttf").await.unwrap().unwrap();
    match events.next().await {
        Some(Ok(fonts::FontSetEventListenerRequest::OnFontSetUpdated { responder, .. })) => {
            responder.send().unwrap()
        }
        other => panic!("expected a second OnFontSetUpdated, got {other:?}"),
    }
    assert!(open(provider.get_typeface(&family_request("Lobster")).await.unwrap()).is_none());
    assert!(manager.list_installed().await.unwrap().is_empty());
    assert_eq!(
        manager.remove("Lobster-Regular.ttf").await.unwrap(),
        Err(ffonts::RemoveError::NotFound)
    );
    // A bundled file is never removable.
    assert_eq!(
        manager.remove("Roboto-Regular.ttf").await.unwrap(),
        Err(ffonts::RemoveError::NotFound)
    );
}

/// K4d: what the server refuses, before anyone else parses it.
#[fuchsia::test]
async fn invalid_misnamed_and_impersonating_fonts_are_refused() {
    let realm = start().await;
    let manager = realm.root.connect_to_protocol_at_exposed_dir::<ffonts::ManagerProxy>().unwrap();
    wait_for_account(&manager).await;
    let lobster = std::fs::read("/pkg/data/testdata/Lobster-Regular.ttf").unwrap();
    let noto = std::fs::read("/pkg/data/testdata/NotoSans-Regular.ttf").unwrap();

    assert_eq!(
        manager.install("garbage.ttf", buffer_of(b"not a font at all")).await.unwrap(),
        Err(ffonts::InstallError::Invalid)
    );
    assert_eq!(
        manager.install("../escape.ttf", buffer_of(&lobster)).await.unwrap(),
        Err(ffonts::InstallError::BadName)
    );
    assert_eq!(
        manager.install("lobster.txt", buffer_of(&lobster)).await.unwrap(),
        Err(ffonts::InstallError::BadName)
    );
    // "Noto Sans" is bundled: a user file may not claim it.
    assert_eq!(
        manager.install("MyNoto.ttf", buffer_of(&noto)).await.unwrap(),
        Err(ffonts::InstallError::ShadowsBundled)
    );
    assert!(manager.list_installed().await.unwrap().is_empty(), "nothing refused is stored");
}
