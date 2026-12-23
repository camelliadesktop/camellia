// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! G8b: the searchable list in the side drawer that picks one language or
//! one time zone (g8_n0_intl_design.md §9).

use camellia_l10n::fl;
use cosmic::Element;
use cosmic::app::context_drawer::{ContextDrawer, context_drawer};
use cosmic::iced::Length;
use cosmic::widget::{button, column, text, text_input};
use icu::normalizer::DecomposingNormalizerBorrowed;

use crate::intl::IntlMsg;
use crate::{Message, languages, zones};

/// What a choice is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Purpose {
    AddLanguage,
    LoginLanguage,
    TimeZone,
}

/// Rows drawn at once; the rest are found by typing.
const SHOWN: usize = 40;

pub struct Item {
    pub value: String,
    pub title: String,
    /// Under the title: a zone's name, or the preview note.
    pub detail: String,
    /// What a search matches, folded.
    key: String,
}

pub struct Chooser {
    pub purpose: Purpose,
    pub search: String,
    items: Vec<Item>,
    /// The matches drawn: an item, and a zone's offset, read only when shown.
    rows: Vec<(usize, Option<String>)>,
    more: bool,
}

impl Chooser {
    /// The languages, without the ones in `chosen`.
    pub fn languages(purpose: Purpose, chosen: &[String]) -> Chooser {
        let items = languages::LANGUAGES
            .iter()
            .filter(|(tag, _, _)| !chosen.iter().any(|c| c == tag))
            .map(|(tag, own, english)| Item {
                value: tag.to_string(),
                title: languages::name(tag),
                detail: if languages::is_rtl(tag) { fl!("preview-rtl") } else { String::new() },
                key: fold(&format!("{own} {english} {tag}")),
            })
            .collect();
        Chooser::new(purpose, items)
    }

    pub fn zones(locale: &icu::locale::Locale) -> Chooser {
        let items = zones::all(locale)
            .into_iter()
            .map(|z| Item {
                key: fold(&format!("{} {}", z.city, z.id.replace(['_', '/'], " "))),
                value: z.id.clone(),
                title: z.city,
                detail: z.id,
            })
            .collect();
        Chooser::new(Purpose::TimeZone, items)
    }

    fn new(purpose: Purpose, items: Vec<Item>) -> Chooser {
        let mut chooser =
            Chooser { purpose, search: String::new(), items, rows: Vec::new(), more: false };
        chooser.set_search(String::new());
        chooser
    }

    pub fn set_search(&mut self, search: String) {
        let found = matches(&self.items, &search);
        self.more = found.len() > SHOWN;
        let zones = self.purpose == Purpose::TimeZone;
        self.rows = found
            .into_iter()
            .take(SHOWN)
            .map(|i| (i, zones.then(|| zones::offset(&self.items[i].value)).flatten()))
            .collect();
        self.search = search;
    }

    /// What Enter picks: the first match of a search.
    pub fn first(&self) -> Option<String> {
        let searching = !self.search.trim().is_empty();
        self.rows.first().filter(|_| searching).map(|(i, _)| self.items[*i].value.clone())
    }

    pub fn search_id() -> cosmic::widget::Id {
        cosmic::widget::Id::new("intl-chooser-search")
    }

    pub fn view(&self) -> ContextDrawer<'_, Message> {
        let spacing = cosmic::theme::spacing();
        let send = Message::Intl;
        let (title, placeholder) = match self.purpose {
            Purpose::AddLanguage => (fl!("add-language"), fl!("search-languages")),
            Purpose::LoginLanguage => (fl!("login-language"), fl!("search-languages")),
            Purpose::TimeZone => (fl!("time-zone"), fl!("search-cities")),
        };
        let search = text_input::search_input(placeholder, self.search.as_str())
            .id(Self::search_id())
            .on_input(move |s| send(IntlMsg::Search(s)))
            .on_submit(move |_| send(IntlMsg::ChooseFirst))
            .on_clear(send(IntlMsg::Search(String::new())))
            .width(Length::Fill);
        let mut list = column::with_capacity(self.rows.len() + 1).spacing(spacing.space_xxxs);
        for (i, offset) in &self.rows {
            let item = &self.items[*i];
            let mut lines = column::with_capacity(2).push(text::body(item.title.as_str()));
            let detail = match offset {
                Some(offset) => format!("{} · {offset}", item.detail),
                None => item.detail.clone(),
            };
            if !detail.is_empty() {
                lines = lines.push(text::caption(detail));
            }
            list = list.push(
                button::custom(lines)
                    .class(cosmic::theme::Button::MenuItem)
                    .padding([spacing.space_xxs, spacing.space_xs])
                    .width(Length::Fill)
                    .on_press(send(IntlMsg::Choose(item.value.clone()))),
            );
        }
        if self.rows.is_empty() {
            list = list.push(text::body(fl!("no-matches")));
        } else if self.more {
            list = list.push(text::caption(fl!("more-matches")));
        }
        let list: Element<'_, Message> = list.into();
        context_drawer(list, send(IntlMsg::CloseChooser)).title(title).header(search)
    }
}

/// The items matching every word of `search`, those with a word starting so
/// first. In the items' own order otherwise.
fn matches(items: &[Item], search: &str) -> Vec<usize> {
    let folded = fold(search);
    let words: Vec<&str> = folded.split_whitespace().collect();
    let starts = |key: &str| words.iter().all(|w| key.split(' ').any(|k| k.starts_with(w)));
    let (mut first, mut rest) = (Vec::new(), Vec::new());
    for (i, item) in items.iter().enumerate() {
        if starts(&item.key) {
            first.push(i);
        } else if words.iter().all(|w| item.key.contains(w)) {
            rest.push(i);
        }
    }
    first.append(&mut rest);
    first
}

/// Lower case without accents, so "αθηνα" finds Αθήνα and "sao" São Paulo.
fn fold(text: &str) -> String {
    DecomposingNormalizerBorrowed::new_nfd()
        .normalize(&text.to_lowercase())
        .chars()
        .filter(|c| !('\u{300}'..='\u{36f}').contains(c))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn first(chooser: &mut Chooser, search: &str) -> Option<String> {
        chooser.set_search(search.into());
        chooser.first()
    }

    #[test]
    fn languages_are_found_by_any_of_their_names() {
        let mut c = Chooser::languages(Purpose::AddLanguage, &["en-US".into()]);
        assert_eq!(first(&mut c, "greek").as_deref(), Some("el"));
        assert_eq!(first(&mut c, "ελλη").as_deref(), Some("el"));
        assert_eq!(first(&mut c, "ESPANOL mex").as_deref(), Some("es-MX"));
        assert_eq!(first(&mut c, "pt-br").as_deref(), Some("pt-BR"));
        assert_eq!(first(&mut c, "united states"), None, "already chosen");
        assert_eq!(first(&mut c, "klingon"), None);
        assert_eq!(first(&mut c, " "), None, "Enter on an empty search picks nothing");
    }

    #[test]
    fn zones_are_found_by_city_or_name() {
        let mut c = Chooser::zones(&"el".parse().unwrap());
        assert_eq!(first(&mut c, "αθηνα").as_deref(), Some("Europe/Athens"));
        assert_eq!(first(&mut c, "athens").as_deref(), Some("Europe/Athens"));
        assert_eq!(first(&mut c, "new york").as_deref(), Some("America/New_York"));
        assert_eq!(first(&mut c, "utc").as_deref(), Some("UTC"));
        c.set_search(String::new());
        assert!(c.more && c.rows.len() == SHOWN);
    }
}
