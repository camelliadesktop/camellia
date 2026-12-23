// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! N3: an app's name and words in the reader's language
//! (documentation/g8_n0_intl_design.md §7.2). `app.ron` and `apps.ron` carry
//! them beside the English; whoever shows them picks once: the store service
//! for the Store and Settings, the library's `watch` pump for the shell.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// One language's words for an app, in `app.ron`. Whatever is left out shows
/// in English.
#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Translation {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub summary: String,
    /// Permission name to the reason for asking.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub reasons: BTreeMap<String, String>,
}

/// The entry of `table` for the first of `languages` (BCP 47, most preferred
/// first) it has, whole or with subtags dropped from the end (`de-AT` reads
/// `de`, `zh-Hant-TW` reads `zh-Hant`). `None` is English: nothing matched, or
/// English came first.
pub fn pick<'a, T>(table: &'a BTreeMap<String, T>, languages: &[String]) -> Option<&'a T> {
    for language in languages {
        let mut tag = language.as_str();
        loop {
            if let Some(found) = table.get(tag) {
                return Some(found);
            }
            let Some((shorter, _)) = tag.rsplit_once('-') else { break };
            tag = shorter;
        }
        if tag == "en" {
            return None;
        }
    }
    None
}

/// Whether `tag` can name a language in a table: `el`, `pt-BR`.
pub fn is_language_tag(tag: &str) -> bool {
    let mut parts = tag.split('-');
    let base = parts.next().unwrap_or_default();
    (2..=3).contains(&base.len())
        && base.bytes().all(|b| b.is_ascii_lowercase())
        && parts.all(|p| (2..=8).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_alphanumeric()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tags(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn the_first_language_with_an_entry_wins() {
        let table: BTreeMap<String, &str> =
            [("de", "Dateien"), ("pt", "Ficheiros"), ("pt-BR", "Arquivos"), ("zh-Hant", "檔案")]
                .map(|(k, v)| (k.to_string(), v))
                .into();
        let pick = |l: &[&str]| pick(&table, &tags(l)).copied();
        assert_eq!(pick(&["de"]), Some("Dateien"));
        assert_eq!(pick(&["de-AT"]), Some("Dateien"));
        assert_eq!(pick(&["pt-BR"]), Some("Arquivos"));
        assert_eq!(pick(&["pt-PT"]), Some("Ficheiros"));
        assert_eq!(pick(&["zh-Hant-TW"]), Some("檔案"), "by its script");
        assert_eq!(pick(&["zh-Hans-CN"]), None, "never another script");
        assert_eq!(pick(&["ja", "de"]), Some("Dateien"), "the second choice");
        assert_eq!(pick(&["en-GB", "de"]), None, "English comes first");
        assert_eq!(pick(&["ja"]), None);
        assert_eq!(pick(&[]), None);
    }

    #[test]
    fn language_tags() {
        for good in ["el", "pt-BR", "zh-Hant-TW", "fil"] {
            assert!(is_language_tag(good), "{good}");
        }
        for bad in ["", "e", "EL", "el_GR", "el-", "greek language"] {
            assert!(!is_language_tag(bad), "{bad}");
        }
    }
}
