// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! G8b: the Region & Language and Date & Time pages (g8_n0_intl_design.md
//! §9). They edit the `intl` section; `camellia_settings` checks it and
//! writes it to setui.

use camellia_l10n::{fl, format};
use cosmic::Element;
use cosmic::app::Task;
use cosmic::iced::Alignment;
use cosmic::widget::{button, dropdown, icon, row, settings, text, text_input};

use crate::chooser::{Chooser, Purpose};
use crate::schema::{self, Page};
use crate::{App, Message, languages, zones};

pub const LANGUAGES_PATH: &str = "intl.languages";
pub const HOUR_CYCLE_PATH: &str = "intl.hour_cycle";
pub const TIME_ZONE_PATH: &str = "intl.time_zone";
pub const LOGIN_LANGUAGE_PATH: &str = "intl.login_language";

/// setui's limit, and the settings service's.
const MAX_LANGUAGES: usize = 10;

/// The hour cycles in the order the choice shows them: automatic, on, off.
const HOUR_CYCLES: [&str; 3] = ["auto", "h23", "h12"];

#[derive(Clone, Debug)]
pub enum IntlMsg {
    /// A language one place up (true) or down.
    Move(usize, bool),
    Remove(usize),
    HourCycle(usize),
    OpenChooser(Purpose),
    Search(String),
    Choose(String),
    ChooseFirst,
    CloseChooser,
}

/// The interface language, for the names of cities.
fn locale() -> icu::locale::Locale {
    use camellia_l10n::LanguageLoader;
    let language = crate::l10n::CATALOGUE.loader().current_language().to_string();
    language.parse().unwrap_or(icu::locale::locale!("en"))
}

impl App {
    fn intl(&self, path: &str) -> String {
        self.config.as_ref().and_then(|d| schema::get_string(d, path)).unwrap_or_default()
    }

    fn languages(&self) -> Vec<String> {
        self.config
            .as_ref()
            .and_then(|d| schema::get_string_list(d, LANGUAGES_PATH))
            .unwrap_or_default()
    }

    fn set_languages(&self, list: &[String]) -> Task<Message> {
        self.config_set(schema::fragment(LANGUAGES_PATH, &schema::literal_string_list(list)))
    }

    pub fn handle_intl(&mut self, msg: IntlMsg) -> Task<Message> {
        match msg {
            IntlMsg::Move(i, up) => {
                let mut list = self.languages();
                let j = if up { i.checked_sub(1) } else { Some(i + 1) };
                if let Some(j) = j.filter(|j| i.max(*j) < list.len()) {
                    list.swap(i, j);
                    return self.set_languages(&list);
                }
            }
            IntlMsg::Remove(i) => {
                let mut list = self.languages();
                if i < list.len() {
                    list.remove(i);
                    return self.set_languages(&list);
                }
            }
            IntlMsg::HourCycle(i) => {
                let Some(cycle) = HOUR_CYCLES.get(i) else { return Task::none() };
                return self
                    .config_set(schema::fragment(HOUR_CYCLE_PATH, &schema::literal_string(cycle)));
            }
            IntlMsg::OpenChooser(purpose) => {
                self.chooser = Some(match purpose {
                    Purpose::TimeZone => Chooser::zones(&locale()),
                    Purpose::AddLanguage => Chooser::languages(purpose, &self.languages()),
                    Purpose::LoginLanguage => Chooser::languages(purpose, &[]),
                });
                self.core.set_show_context(true);
                return text_input::focus(Chooser::search_id());
            }
            IntlMsg::Search(search) => {
                if let Some(chooser) = &mut self.chooser {
                    chooser.set_search(search);
                }
            }
            IntlMsg::ChooseFirst => {
                if let Some(value) = self.chooser.as_ref().and_then(Chooser::first) {
                    return self.handle_intl(IntlMsg::Choose(value));
                }
            }
            IntlMsg::Choose(value) => {
                let Some(chooser) = &self.chooser else { return Task::none() };
                let purpose = chooser.purpose;
                self.close_chooser();
                let literal = schema::literal_string(&value);
                return match purpose {
                    Purpose::AddLanguage => {
                        let mut list = self.languages();
                        if list.contains(&value) || list.len() >= MAX_LANGUAGES {
                            return Task::none();
                        }
                        list.push(value);
                        self.set_languages(&list)
                    }
                    Purpose::LoginLanguage => {
                        self.config_set(schema::fragment(LOGIN_LANGUAGE_PATH, &literal))
                    }
                    Purpose::TimeZone => {
                        self.config_set(schema::fragment(TIME_ZONE_PATH, &literal))
                    }
                };
            }
            IntlMsg::CloseChooser => self.close_chooser(),
        }
        Task::none()
    }

    /// Close the drawer if the chooser is what it shows.
    pub fn close_chooser(&mut self) {
        if self.chooser.take().is_some() {
            self.core.set_show_context(false);
        }
    }
}

/// An admin's row: its value and Change, or the value and why it is fixed.
fn machine_row<'a>(
    app: &App,
    label: String,
    description: String,
    value: String,
    purpose: Purpose,
) -> Element<'a, Message> {
    if !app.admin {
        return settings::item::builder(label)
            .description(fl!("admin-only"))
            .control(text::body(value))
            .into();
    }
    let control = row::with_capacity(2)
        .spacing(cosmic::theme::spacing().space_xs)
        .align_y(Alignment::Center)
        .push(text::body(value))
        .push(
            button::standard(fl!("change")).on_press(Message::Intl(IntlMsg::OpenChooser(purpose))),
        );
    settings::item::builder(label).description(description).control(control).into()
}

/// The date and time as the desktop writes them.
fn now() -> String {
    let f = format::current();
    let now = f.now();
    format!("{} {}", f.date(now.date()), f.time(now.time()))
}

fn reset(page: Page) -> Element<'static, Message> {
    button::standard(fl!("reset-page")).on_press(Message::ResetPage(page)).into()
}

pub fn region_view(app: &App) -> Element<'_, Message> {
    let spacing = cosmic::theme::spacing();
    let chosen = app.languages();
    let login = languages::name(&app.intl(LOGIN_LANGUAGE_PATH));
    let mut section = settings::section().title(fl!("languages"));
    if chosen.is_empty() {
        section = section.add(
            settings::item::builder(login.clone())
                .description(fl!("languages-none"))
                .control(text::body("")),
        );
    }
    let n = chosen.len();
    for (i, tag) in chosen.iter().enumerate() {
        let control = |name: &'static str, msg: Option<IntlMsg>| {
            button::icon(icon::from_name(name).size(16)).on_press_maybe(msg.map(Message::Intl))
        };
        let controls = row::with_capacity(3)
            .spacing(spacing.space_xxs)
            .align_y(Alignment::Center)
            .push(control("go-up-symbolic", (i > 0).then_some(IntlMsg::Move(i, true))))
            .push(control("go-down-symbolic", (i + 1 < n).then_some(IntlMsg::Move(i, false))))
            .push(control("edit-delete-symbolic", Some(IntlMsg::Remove(i))));
        let mut item = settings::item::builder(languages::name(tag));
        if languages::is_rtl(tag) {
            item = item.description(fl!("preview-rtl"));
        }
        section = section.add(item.control(controls));
    }
    section = section.add(
        settings::item::builder(fl!("add-language"))
            .description(fl!("languages-description"))
            .control(
                button::standard(fl!("add")).on_press_maybe(
                    (n < MAX_LANGUAGES)
                        .then_some(Message::Intl(IntlMsg::OpenChooser(Purpose::AddLanguage))),
                ),
            ),
    );
    settings::view_column(vec![
        section.into(),
        text::caption(fl!("languages-applied")).into(),
        settings::section()
            .title(fl!("formats"))
            .add(settings::item(fl!("date-time"), text::body(now())))
            .add(settings::item(
                fl!("first-weekday"),
                text::body(format::current().first_weekday_name()),
            ))
            .add(settings::item(
                fl!("numbers"),
                text::body(format::current().number(1_234_567.89, 2)),
            ))
            .into(),
        settings::section()
            .title(fl!("login-screen"))
            .add(machine_row(
                app,
                fl!("login-language"),
                fl!("login-language-description"),
                login,
                Purpose::LoginLanguage,
            ))
            .into(),
        reset(Page::RegionLanguage),
    ])
    .into()
}

pub fn date_time_view(app: &App) -> Element<'_, Message> {
    let id = app.intl(TIME_ZONE_PATH);
    let city = zones::city(&id, &locale());
    let zone = if city == id { city } else { format!("{city} — {id}") };
    let cycle = app.intl(HOUR_CYCLE_PATH);
    let options = vec![fl!("automatic"), fl!("on"), fl!("off")];
    let section = settings::section()
        .add(
            settings::item::builder(fl!("date-time"))
                .description(fl!("from-the-network"))
                .control(text::body(now())),
        )
        .add(machine_row(
            app,
            fl!("time-zone"),
            zones::offset(&id).unwrap_or_default(),
            zone,
            Purpose::TimeZone,
        ))
        .add(
            settings::item::builder(fl!("hour-clock"))
                .description(fl!("hour-clock-automatic"))
                .control(dropdown(options, HOUR_CYCLES.iter().position(|c| *c == cycle), |i| {
                    Message::Intl(IntlMsg::HourCycle(i))
                })),
        );
    settings::view_column(vec![section.into(), reset(Page::DateTime)]).into()
}

/// The page's keys at their packaged defaults; a standard account's reset
/// leaves the machine's alone.
pub fn reset_fragments(page: Page, defaults: &ron::Value, admin: bool) -> Vec<String> {
    let paths: &[&str] = match page {
        Page::RegionLanguage => &[LANGUAGES_PATH, LOGIN_LANGUAGE_PATH],
        Page::DateTime => &[HOUR_CYCLE_PATH, TIME_ZONE_PATH],
        _ => &[],
    };
    paths
        .iter()
        .filter(|path| admin || !schema::is_machine_key(path))
        .filter_map(|path| {
            let literal = schema::get_string(defaults, path)
                .map(|s| schema::literal_string(&s))
                .or_else(|| {
                    schema::get_string_list(defaults, path).map(|l| schema::literal_string_list(&l))
                })?;
            Some(schema::fragment(path, &literal))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reset_leaves_the_machines_keys_to_an_admin() {
        let defaults: ron::Value = ron::from_str(crate::DEFAULTS).unwrap();
        let reset = |page, admin| reset_fragments(page, &defaults, admin);
        assert_eq!(
            reset(Page::RegionLanguage, true),
            ["(intl: (languages: []))", "(intl: (login_language: \"en-US\"))"]
        );
        assert_eq!(reset(Page::RegionLanguage, false), ["(intl: (languages: []))"]);
        assert_eq!(
            reset(Page::DateTime, true),
            ["(intl: (hour_cycle: \"auto\"))", "(intl: (time_zone: \"UTC\"))"]
        );
        assert_eq!(reset(Page::DateTime, false), ["(intl: (hour_cycle: \"auto\"))"]);
        assert!(reset(Page::Input, true).is_empty());
    }
}
