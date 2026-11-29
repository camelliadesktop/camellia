// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! What a font file says about itself: one [`FaceRecord`] per face.
//!
//! Names and styles come from fontdb, deliberately, because fontdb is what
//! every client registers faces with: a family the server reports is then the
//! family a client's database knows, spelled identically. Coverage and the
//! full name come from skrifa. Both arrive through cosmic-text's re-exports, so
//! the server parses with the same crate versions as its clients.

use crate::charset::{CharSet, Coverage, Interner};
use crate::index::{FaceRecord, Slant, Style};
use cosmic_text::fontdb;
use cosmic_text::skrifa::string::StringId;
use cosmic_text::skrifa::{self, MetadataProvider};
use std::rc::Rc;
use std::sync::Arc;

/// Every face in `data`. A file that does not parse yields no faces; that is
/// the caller's WARN, not a panic. Coverage is lazy ([`Coverage`]) and keeps
/// `data` alive to compute it; the mapping costs address space, not memory.
pub fn parse(
    asset_id: u32,
    data: Arc<dyn AsRef<[u8]> + Send + Sync>,
    interner: &Rc<Interner>,
) -> Vec<FaceRecord> {
    let mut db = fontdb::Database::new();
    let ids = db.load_font_source(fontdb::Source::Binary(data.clone()));
    let bytes: &[u8] = (*data).as_ref();
    ids.iter()
        .filter_map(|&id| {
            let info = db.face(id)?;
            let family = info.families.first()?.0.clone();
            let font = skrifa::FontRef::from_index(bytes, info.index).ok()?;
            let coverage = {
                let (data, interner, index) = (data.clone(), interner.clone(), info.index);
                Coverage::lazy(move || {
                    let bytes: &[u8] = (*data).as_ref();
                    let set = skrifa::FontRef::from_index(bytes, index)
                        .map(|font| {
                            CharSet::from_code_points(font.charmap().mappings().map(|(c, _)| c))
                        })
                        .unwrap_or_default();
                    interner.intern(set)
                })
            };
            let full_name = font
                .localized_strings(StringId::FULL_NAME)
                .english_or_first()
                .map(|s| s.to_string())
                .unwrap_or_else(|| family.clone());
            Some(FaceRecord {
                asset_id,
                font_index: info.index,
                family,
                postscript_name: info.post_script_name.clone(),
                full_name,
                style: Style {
                    slant: match info.style {
                        fontdb::Style::Normal => Slant::Upright,
                        fontdb::Style::Italic => Slant::Italic,
                        fontdb::Style::Oblique => Slant::Oblique,
                    },
                    weight: info.weight.0,
                    width: info.stretch.to_number(),
                },
                monospaced: info.monospaced,
                coverage,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    static ROBOTO_BOLD: &[u8] =
        include_bytes!("../../../../prebuilt/third_party/fonts/roboto/Roboto-Bold.ttf");

    #[test]
    fn parses_names_style_and_coverage_from_a_real_file() {
        let faces = parse(7, Arc::new(ROBOTO_BOLD), &Rc::new(Interner::default()));
        assert_eq!(faces.len(), 1);
        let face = &faces[0];
        assert_eq!(face.asset_id, 7);
        assert_eq!(face.family, "Roboto");
        assert_eq!(face.postscript_name, "Roboto-Bold");
        assert_eq!(face.style, Style { slant: Slant::Upright, weight: 700, width: 5 });
        assert!(!face.monospaced);
        // Latin, Greek and Cyrillic, but not Hebrew.
        assert!(!face.coverage.is_computed());
        assert!(face.coverage.contains_all(&['A' as u32, 'λ' as u32, 'Ж' as u32]));
        assert!(!face.coverage.get().contains('א' as u32));
    }

    #[test]
    fn garbage_yields_no_faces() {
        assert!(parse(0, Arc::new(&b"not a font"[..]), &Rc::new(Interner::default())).is_empty());
    }
}
