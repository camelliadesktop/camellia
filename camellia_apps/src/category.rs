// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! E4b: the launcher's categories, from what an app says it is in
//! freedesktop's words (`app.ron`'s `categories`).

/// In the order they are shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Category {
    Productivity,
    Media,
    Internet,
    System,
    Utilities,
}

impl Category {
    pub const ALL: [Category; 5] =
        [Self::Productivity, Self::Media, Self::Internet, Self::System, Self::Utilities];

    /// The freedesktop categories that are this one. Utilities has none: it is
    /// where an app goes that no other takes.
    fn words(self) -> &'static [&'static str] {
        match self {
            Self::Productivity => &[
                "Office",
                "TextEditor",
                "WordProcessor",
                "Spreadsheet",
                "Presentation",
                "Calendar",
                "ContactManagement",
                "ProjectManagement",
            ],
            Self::Media => &["AudioVideo", "Audio", "Video", "Graphics", "Photography", "Game"],
            Self::Internet => {
                &["Network", "WebBrowser", "Email", "Chat", "InstantMessaging", "News"]
            }
            Self::System => &["System", "Settings", "FileManager", "Monitor", "PackageManager"],
            Self::Utilities => &[],
        }
    }

    /// The first of [`Self::ALL`] that any of `words` belongs to.
    pub fn of(words: &[String]) -> Self {
        Self::ALL
            .into_iter()
            .find(|c| words.iter().any(|w| c.words().contains(&w.as_str())))
            .unwrap_or(Self::Utilities)
    }

    /// The one after `shown` (or before it, going `back`), round through all of
    /// them together (`None`).
    pub fn cycle(shown: Option<Self>, back: bool) -> Option<Self> {
        let stops = Self::ALL.len() + 1;
        let at = shown.map_or(0, |c| 1 + c as usize);
        let next = (at + if back { stops - 1 } else { 1 }) % stops;
        next.checked_sub(1).map(|i| Self::ALL[i])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_category_that_takes_an_app_has_it() {
        let of =
            |words: &[&str]| Category::of(&words.iter().map(|w| w.to_string()).collect::<Vec<_>>());
        assert_eq!(of(&["Utility", "TextEditor"]), Category::Productivity);
        assert_eq!(of(&["System", "FileManager"]), Category::System);
        assert_eq!(of(&["Development"]), Category::Utilities);
        assert_eq!(of(&["SomethingNew"]), Category::Utilities);
        assert_eq!(of(&[]), Category::Utilities);
    }

    #[test]
    fn tab_goes_round_every_category_both_ways() {
        let mut shown = None;
        for expected in Category::ALL.into_iter().map(Some).chain([None]) {
            let before = shown;
            shown = Category::cycle(shown, false);
            assert_eq!(shown, expected);
            assert_eq!(Category::cycle(shown, true), before);
        }
    }
}
