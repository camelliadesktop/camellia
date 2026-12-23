// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! G8b: the languages Settings offers -- every one libcosmic is translated
//! into, and the regional variants that change the formats
//! (g8_n0_intl_design.md §9). ICU4X does not expose display names, so they
//! are written here: each language's own name, then English.
//!
//! `pt` is absent on purpose: CLDR's plain `pt` formats as Brazil does, so
//! Portugal is `pt-PT` (which finds the `pt` translations). Every row must be
//! drawable: camellia_font_server's integration test reads this table (N5).

/// (tag, own name, English name), sorted by the English name's language.
pub const LANGUAGES: &[(&str, &str, &str)] = &[
    ("af", "Afrikaans", "Afrikaans"),
    ("ar", "العربية", "Arabic"),
    ("be", "Беларуская", "Belarusian"),
    ("bg", "Български", "Bulgarian"),
    ("bn", "বাংলা", "Bangla"),
    ("ca", "Català", "Catalan"),
    ("cs", "Čeština", "Czech"),
    ("da", "Dansk", "Danish"),
    ("de", "Deutsch", "German"),
    ("de-AT", "Deutsch (Österreich)", "German (Austria)"),
    ("de-CH", "Deutsch (Schweiz)", "German (Switzerland)"),
    ("el", "Ελληνικά", "Greek"),
    ("en-AU", "English (Australia)", "English (Australia)"),
    ("en-CA", "English (Canada)", "English (Canada)"),
    ("en-150", "English (Europe)", "English (Europe)"),
    ("en-IN", "English (India)", "English (India)"),
    ("en-IE", "English (Ireland)", "English (Ireland)"),
    ("en-GB", "English (United Kingdom)", "English (United Kingdom)"),
    ("en-US", "English (United States)", "English (United States)"),
    ("eo", "Esperanto", "Esperanto"),
    ("es", "Español (España)", "Spanish (Spain)"),
    ("es-419", "Español (Latinoamérica)", "Spanish (Latin America)"),
    ("es-MX", "Español (México)", "Spanish (Mexico)"),
    ("et", "Eesti", "Estonian"),
    ("eu", "Euskara", "Basque"),
    ("fa", "فارسی", "Persian"),
    ("fi", "Suomi", "Finnish"),
    ("fil", "Filipino", "Filipino"),
    ("fr", "Français", "French"),
    ("fr-BE", "Français (Belgique)", "French (Belgium)"),
    ("fr-CA", "Français (Canada)", "French (Canada)"),
    ("fr-CH", "Français (Suisse)", "French (Switzerland)"),
    ("fy", "Frysk", "Western Frisian"),
    ("ga", "Gaeilge", "Irish"),
    ("gd", "Gàidhlig", "Scottish Gaelic"),
    ("gl", "Galego", "Galician"),
    ("gu", "ગુજરાતી", "Gujarati"),
    ("he", "עברית", "Hebrew"),
    ("hi", "हिन्दी", "Hindi"),
    ("hr", "Hrvatski", "Croatian"),
    ("hu", "Magyar", "Hungarian"),
    ("id", "Bahasa Indonesia", "Indonesian"),
    ("ie", "Interlingue", "Interlingue"),
    ("is", "Íslenska", "Icelandic"),
    ("it", "Italiano", "Italian"),
    ("ja", "日本語", "Japanese"),
    ("jv", "Basa Jawa", "Javanese"),
    ("ka", "ქართული", "Georgian"),
    ("kab", "Taqbaylit", "Kabyle"),
    ("kk", "Қазақ тілі", "Kazakh"),
    ("kmr", "Kurmancî", "Northern Kurdish"),
    ("kn", "ಕನ್ನಡ", "Kannada"),
    ("ko", "한국어", "Korean"),
    ("li", "Limburgs", "Limburgish"),
    ("lo", "ລາວ", "Lao"),
    ("lt", "Lietuvių", "Lithuanian"),
    ("ml", "മലയാളം", "Malayalam"),
    ("ms", "Bahasa Melayu", "Malay"),
    ("nb-NO", "Norsk bokmål", "Norwegian Bokmål"),
    ("nl", "Nederlands", "Dutch"),
    ("nl-BE", "Nederlands (België)", "Dutch (Belgium)"),
    ("nn", "Norsk nynorsk", "Norwegian Nynorsk"),
    ("oc", "Occitan", "Occitan"),
    ("pa", "ਪੰਜਾਬੀ", "Punjabi"),
    ("pl", "Polski", "Polish"),
    ("pt-BR", "Português (Brasil)", "Portuguese (Brazil)"),
    ("pt-PT", "Português (Portugal)", "Portuguese (Portugal)"),
    ("ro", "Română", "Romanian"),
    ("ru", "Русский", "Russian"),
    ("sat", "ᱥᱟᱱᱛᱟᱲᱤ", "Santali"),
    ("sk", "Slovenčina", "Slovak"),
    ("sl", "Slovenščina", "Slovenian"),
    ("sr", "Српски", "Serbian"),
    ("sr-Latn", "Srpski (latinica)", "Serbian (Latin)"),
    ("sv", "Svenska", "Swedish"),
    ("ta", "தமிழ்", "Tamil"),
    ("th", "ไทย", "Thai"),
    ("ti", "ትግርኛ", "Tigrinya"),
    ("tr", "Türkçe", "Turkish"),
    ("uk", "Українська", "Ukrainian"),
    ("uz", "O‘zbek", "Uzbek"),
    ("vi", "Tiếng Việt", "Vietnamese"),
    ("yue-Hant", "粵語", "Cantonese"),
    ("zh-Hans", "简体中文", "Chinese (Simplified)"),
    ("zh-Hant", "繁體中文", "Chinese (Traditional)"),
];

/// Right-to-left languages: offered as a preview (§0's scope), because the
/// toolkit draws their text but does not mirror its layout.
const RTL: &[&str] = &["ar", "fa", "he", "ur"];

pub fn is_rtl(tag: &str) -> bool {
    RTL.contains(&tag.split('-').next().unwrap_or(tag))
}

/// "Ελληνικά — Greek"; the name once when both are the same, and the tag
/// for one the table does not have (set with `settings-ctl`).
pub fn name(tag: &str) -> String {
    match LANGUAGES.iter().find(|(t, _, _)| *t == tag) {
        Some((_, own, english)) if own == english => own.to_string(),
        // A line runs the way its first letter does: the left-to-right mark
        // keeps the own name first here too.
        Some((_, own, english)) if is_rtl(tag) => format!("\u{200E}{own} — {english}"),
        Some((_, own, english)) => format!("{own} — {english}"),
        None => tag.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tag_is_canonical_and_offered_once() {
        let mut seen = std::collections::BTreeSet::new();
        for (tag, own, english) in LANGUAGES {
            let locale: icu::locale::Locale = tag.parse().unwrap_or_else(|e| panic!("{tag}: {e}"));
            assert_eq!(locale.to_string(), *tag, "the settings service stores it as offered");
            assert!(seen.insert(tag) && !own.is_empty() && !english.is_empty());
        }
    }

    #[test]
    fn names() {
        assert_eq!(name("el"), "Ελληνικά — Greek");
        assert_eq!(name("ar"), "\u{200E}العربية — Arabic");
        assert_eq!(name("en-GB"), "English (United Kingdom)");
        assert_eq!(name("tlh"), "tlh");
        assert!(is_rtl("ar") && is_rtl("fa-AF") && !is_rtl("el"));
    }
}
