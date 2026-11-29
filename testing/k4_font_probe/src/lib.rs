// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! K4 spike probe: measurements for `documentation/k4_font_architecture.md`.
//!
//! Every result is an `INFO` line prefixed `K4|` so a run can be grepped into
//! the design doc. The tests assert only what must hold for the probe itself to
//! be meaningful (the collection is present, faces register); the numbers are
//! the deliverable.

use cosmic_text::{Attrs, Buffer, Family, FontSystem, Metrics, Shaping, fontdb};
use fidl_fuchsia_io as fio;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, OnceLock};

const ASSETS: &str = "/pkg/data/assets";

fn now_us() -> i64 {
    zx::MonotonicInstant::get().into_nanos() / 1_000
}

/// Every font file in the package, sorted by name.
fn asset_names() -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(ASSETS)
        .expect("the probe package carries the collection")
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".ttf") || n.ends_with(".ttc") || n.ends_with(".otf"))
        .collect();
    names.sort();
    names
}

/// The provider's path: a COW clone of the blob, mapped read-only.
fn map_asset(name: &str) -> (zx::Vmo, Arc<camellia_fonts::FontData>) {
    let file = std::fs::File::open(format!("{ASSETS}/{name}")).unwrap();
    let len = file.metadata().unwrap().len() as usize;
    let vmo = fdio::get_vmo_copy_from_file(&file).unwrap();
    let data = camellia_fonts::FontData::map_vmo(&vmo, len).unwrap();
    (vmo, Arc::new(data))
}

fn log_vmo(label: &str, vmo: &zx::Vmo) {
    let info = vmo.info().unwrap();
    log::info!(
        "K4|vmo|{label}|koid={:?}|parent={:?}|size={}|committed={}|populated={}|flags={:?}",
        info.koid,
        info.parent_koid,
        info.size_bytes,
        info.committed_bytes,
        info.populated_bytes,
        info.flags
    );
}

/// Q1: the collection, and what an *eager* registration of all of it costs.
#[fuchsia::test]
async fn q1_inventory_and_eager_registration() {
    let names = asset_names();
    assert!(!names.is_empty());

    let t0 = now_us();
    let mapped: Vec<(String, zx::Vmo, Arc<camellia_fonts::FontData>)> = names
        .iter()
        .map(|n| {
            let (vmo, data) = map_asset(n);
            (n.clone(), vmo, data)
        })
        .collect();
    let t_map = now_us() - t0;
    let bytes: usize = mapped.iter().map(|(_, _, d)| d.len()).sum();

    let mut db = fontdb::Database::new();
    let t1 = now_us();
    let mut per_file = Vec::new();
    for (name, _, data) in &mapped {
        let ids = db.load_font_source(fontdb::Source::Binary(data.clone()));
        per_file.push((name.clone(), ids.len()));
    }
    let t_parse = now_us() - t1;

    let mut families: BTreeMap<String, usize> = BTreeMap::new();
    for face in db.faces() {
        if let Some((name, _)) = face.families.first() {
            *families.entry(name.clone()).or_default() += 1;
        }
    }
    let populated: u64 = mapped.iter().map(|(_, v, _)| v.info().unwrap().populated_bytes).sum();

    log::info!(
        "K4|q1|files={}|bytes={}|faces={}|families={}|map_us={}|parse_us={}|populated_after_parse={}",
        names.len(),
        bytes,
        db.len(),
        families.len(),
        t_map,
        t_parse,
        populated
    );
    for (name, n) in &per_file {
        log::info!("K4|q1|file|{name}|faces={n}");
    }
    for (family, n) in &families {
        log::info!("K4|q1|family|{family}|faces={n}");
    }
}

/// Q3/§3: how GetBackingMemory hands out a blob, under each flag.
#[fuchsia::test]
async fn q3_vmo_identity() {
    let name = "NotoSansCJK-Regular.ttc";
    let path = format!("{ASSETS}/{name}");

    for flags in [
        ("READ", fio::VmoFlags::READ),
        ("READ", fio::VmoFlags::READ),
        ("READ|PRIVATE_CLONE", fio::VmoFlags::READ | fio::VmoFlags::PRIVATE_CLONE),
        ("READ|PRIVATE_CLONE", fio::VmoFlags::READ | fio::VmoFlags::PRIVATE_CLONE),
        ("READ|SHARED_BUFFER", fio::VmoFlags::READ | fio::VmoFlags::SHARED_BUFFER),
        ("READ|SHARED_BUFFER", fio::VmoFlags::READ | fio::VmoFlags::SHARED_BUFFER),
    ] {
        let file = fuchsia_fs::file::open_in_namespace(&path, fio::PERM_READABLE).unwrap();
        match file.get_backing_memory(flags.1).await.unwrap() {
            Ok(vmo) => log_vmo(flags.0, &vmo),
            Err(s) => log::info!("K4|vmo|{}|error={:?}", flags.0, zx::Status::err_from_raw(s)),
        }
    }

    // What the stock font server does (fdio_get_vmo_copy), then fault in every
    // page through a mapping and look again: a COW child that is only read must
    // commit nothing of its own.
    let (vmo, data) = map_asset(name);
    log_vmo("fdio_copy", &vmo);
    let t0 = now_us();
    let sum: u64 = data.as_ref().as_ref().iter().step_by(4096).map(|b| *b as u64).sum();
    log::info!("K4|vmo|touch_all_pages_us={}|checksum={sum}", now_us() - t0);
    log_vmo("fdio_copy_after_touch", &vmo);
}

/// A font source mapped the first time anything reads it.
struct LazyFile {
    name: String,
    data: OnceLock<Arc<camellia_fonts::FontData>>,
    touched: Arc<Mutex<Vec<String>>>,
}

impl AsRef<[u8]> for LazyFile {
    fn as_ref(&self) -> &[u8] {
        self.data
            .get_or_init(|| {
                self.touched.lock().unwrap().push(self.name.clone());
                map_asset(&self.name).1
            })
            .as_ref()
            .as_ref()
    }
}

/// cosmic-text's unix fallback names, mapped onto what Fuchsia ships.
const ALIASES: &[(&str, &str)] = &[
    ("Noto Naskh Arabic UI", "Noto Sans Arabic"),
    ("Noto Sans Bengali UI", "Noto Sans Bengali"),
    ("Noto Sans Devanagari UI", "Noto Sans Devanagari"),
    ("Noto Sans Gujarati UI", "Noto Sans Gujarati"),
    ("Noto Sans Malayalam UI", "Noto Sans Malayalam"),
    ("Noto Sans Tamil UI", "Noto Sans Tamil"),
    ("Noto Sans Thai UI", "Noto Sans Thai"),
];

/// Builds the metadata a provider index would carry, by one eager parse.
fn index() -> Vec<(String, fontdb::FaceInfo)> {
    let mut db = fontdb::Database::new();
    let mut out = Vec::new();
    for name in asset_names() {
        let (_vmo, data) = map_asset(&name);
        for id in db.load_font_source(fontdb::Source::Binary(data)) {
            out.push((name.clone(), db.face(id).unwrap().clone()));
        }
    }
    out
}

/// Registers `index` without parsing, every file behind a [`LazyFile`].
fn lazy_db(
    index: &[(String, fontdb::FaceInfo)],
    aliases: bool,
    touched: &Arc<Mutex<Vec<String>>>,
) -> fontdb::Database {
    let mut sources: BTreeMap<String, fontdb::Source> = BTreeMap::new();
    let mut db = fontdb::Database::new();
    for (name, info) in index {
        let source = sources
            .entry(name.clone())
            .or_insert_with(|| {
                fontdb::Source::Binary(Arc::new(LazyFile {
                    name: name.clone(),
                    data: OnceLock::new(),
                    touched: touched.clone(),
                }))
            })
            .clone();
        let mut info = info.clone();
        info.id = fontdb::ID::dummy();
        info.source = source;
        if aliases {
            let extra: Vec<_> = ALIASES
                .iter()
                .filter(|(real, _)| info.families.iter().any(|(f, _)| f == real))
                .map(|(_, alias)| (alias.to_string(), fontdb::Language::English_UnitedStates))
                .collect();
            info.families.extend(extra);
        }
        db.push_face_info(info);
    }
    db.set_sans_serif_family("Roboto");
    db.set_monospace_family("Roboto Mono");
    db
}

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

/// Shapes `text`, returning (glyphs, notdef glyphs, families used).
fn shape(fs: &mut FontSystem, text: &str) -> (usize, usize, Vec<String>) {
    let mut buffer = Buffer::new(fs, Metrics::new(14.0, 20.0));
    buffer.set_size(Some(2000.0), Some(100.0));
    buffer.set_text(text, &Attrs::new().family(Family::SansSerif), Shaping::Advanced, None);
    buffer.shape_until_scroll(fs, false);
    let (mut glyphs, mut notdef, mut fams) = (0, 0, Vec::<String>::new());
    for run in buffer.layout_runs() {
        for g in run.glyphs {
            glyphs += 1;
            if g.glyph_id == 0 {
                notdef += 1;
            }
            let fam = fs
                .db()
                .face(g.font_id)
                .and_then(|f| f.families.first().map(|(n, _)| n.clone()))
                .unwrap_or_default();
            if !fams.contains(&fam) {
                fams.push(fam);
            }
        }
    }
    (glyphs, notdef, fams)
}

fn coverage_pass(label: &str, mut fs: FontSystem, touched: &Arc<Mutex<Vec<String>>>) {
    for (script, text) in SAMPLES {
        let before = touched.lock().unwrap().len();
        let t0 = now_us();
        let (glyphs, notdef, fams) = shape(&mut fs, text);
        let us = now_us() - t0;
        let newly: Vec<String> = touched.lock().unwrap()[before..].to_vec();
        log::info!(
            "K4|cov|{label}|{script}|glyphs={glyphs}|notdef={notdef}|faces=[{}]|us={us}|mapped=[{}]",
            fams.join(", "),
            newly.join(", ")
        );
    }
    log::info!("K4|cov|{label}|files_mapped_total={}", touched.lock().unwrap().len());
}

/// Q3: lazy registration of the whole collection, and the cost of a miss.
#[fuchsia::test]
async fn q3_lazy_registration() {
    let t0 = now_us();
    let index = index();
    log::info!("K4|lazy|index_build_us={}|faces={}", now_us() - t0, index.len());

    let touched = Arc::new(Mutex::new(Vec::new()));
    let t1 = now_us();
    let db = lazy_db(&index, true, &touched);
    let t_push = now_us() - t1;
    let t2 = now_us();
    let mut fs = FontSystem::new_with_locale_and_db("en-US".to_string(), db);
    let t_fs = now_us() - t2;
    log::info!(
        "K4|lazy|push_face_info_us={t_push}|font_system_us={t_fs}|mapped_at_construction={}",
        touched.lock().unwrap().len()
    );

    // A paragraph of ordinary UI text touches only the default face.
    let t3 = now_us();
    let (_, notdef, fams) = shape(&mut fs, "Settings  Display  Keyboard  About Camellia");
    log::info!(
        "K4|lazy|latin_paragraph_us={}|notdef={notdef}|faces=[{}]|mapped=[{}]",
        now_us() - t3,
        fams.join(", "),
        touched.lock().unwrap().join(", ")
    );

    // A code point nothing covers drives cosmic-text's last-resort stage, which
    // walks every face: this is the worst case for lazy registration.
    let before = touched.lock().unwrap().len();
    let t4 = now_us();
    let (_, notdef, _) = shape(&mut fs, "\u{0378}");
    log::info!(
        "K4|lazy|uncovered_codepoint_us={}|notdef={notdef}|files_mapped_by_miss={}",
        now_us() - t4,
        touched.lock().unwrap().len() - before
    );
    let t5 = now_us();
    let _ = shape(&mut fs, "\u{0379}");
    log::info!("K4|lazy|second_uncovered_codepoint_us={}", now_us() - t5);
}

/// Today's tofu: the K2 plan, the whole collection, and the alias fix.
#[fuchsia::test]
async fn q_script_coverage() {
    let index = index();

    // (a) What an app's database holds today (FontPlan::v1). libcosmic also
    // embeds Open Sans and Noto Sans Mono, which cover Latin/Greek/Cyrillic only.
    let k2_files = [
        "Roboto-Regular.ttf",
        "Roboto-Bold.ttf",
        "RobotoMono-Regular.ttf",
        "NotoSansCJK-Regular.ttc",
        "NotoColorEmoji.ttf",
    ];
    let k2: Vec<_> =
        index.iter().filter(|(n, _)| k2_files.contains(&n.as_str())).cloned().collect();
    let touched = Arc::new(Mutex::new(Vec::new()));
    coverage_pass(
        "k2_plan",
        FontSystem::new_with_locale_and_db("en-US".into(), lazy_db(&k2, false, &touched)),
        &touched,
    );

    // (b) The whole collection, names as shipped.
    let touched = Arc::new(Mutex::new(Vec::new()));
    coverage_pass(
        "all_no_alias",
        FontSystem::new_with_locale_and_db("en-US".into(), lazy_db(&index, false, &touched)),
        &touched,
    );

    // (c) The whole collection with cosmic-text's names aliased on.
    let touched = Arc::new(Mutex::new(Vec::new()));
    coverage_pass(
        "all_alias",
        FontSystem::new_with_locale_and_db("en-US".into(), lazy_db(&index, true, &touched)),
        &touched,
    );
}
