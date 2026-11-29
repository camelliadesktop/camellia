// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Settings > Fonts: live typography preview card, interface & monospace font
//! selection, text rendering style, installed fonts, and starred/all library.

use cosmic::Element;
use cosmic::iced::{Alignment, Length};
use cosmic::widget::{button, column, container, dropdown, row, settings, text, toggler};

use crate::schema::Page;
use crate::{App, Message};

/// Events emitted by the Fonts page.
#[derive(Clone, Debug)]
pub enum FontsMsg {
    Choose { mono: bool, index: usize },
    Weight { mono: bool, index: usize },
    Star(String),
    Hinting(bool),
    Remove(String),
}

pub fn view(app: &App) -> Element<'_, Message> {
    let spacing = cosmic::theme::spacing();
    let fonts = app.fonts();
    let mut col = settings::view_column(Vec::new());

    // Live typography preview card.
    let (ui_family, ui_weight) = app.effective_font(false);
    let (mono_family, mono_weight) = app.effective_font(true);
    let preview = container(
        column::with_capacity(3)
            .spacing(spacing.space_xs)
            .push(text::title3("The quick brown fox jumps over the lazy dog."))
            .push(text::caption(format!(
                "Interface: {ui_family} ({})  ·  Monospace: {mono_family} ({})",
                crate::fonts::weight_name(ui_weight),
                crate::fonts::weight_name(mono_weight),
            )))
            .push(text::monotext("fn main() { println!(\"Hello, Camellia 0123456789\"); }")),
    )
    .padding(spacing.space_m)
    .width(Length::Fill)
    .class(cosmic::style::Container::Card);
    col = col.push(preview);

    // Typography pickers.
    let mut choose = settings::section().title("Typography");
    for mono in [false, true] {
        let current = if mono { fonts.monospace.as_ref() } else { fonts.interface.as_ref() };
        let options = app.font_options(mono);
        let mut shown =
            vec![if mono { "Default (JetBrains Mono)".to_string() } else { "Default".to_string() }];
        shown.extend(options.iter().map(|f| f.name.clone()));
        let selected = match current {
            None => Some(0),
            Some(c) => options.iter().position(|f| f.name == c.family).map(|i| i + 1),
        };
        let label = if mono { "Monospace font" } else { "Interface font" };
        let description = if mono {
            "Used in terminals, code editors, and fixed-width text."
        } else {
            "Used for window titles, menus, and apps. Default is IBM Plex Sans."
        };
        choose = choose.add(settings::item::builder(label).description(description).control(
            dropdown(shown, selected, move |index| {
                Message::Fonts(FontsMsg::Choose { mono, index })
            }),
        ));
        let weights = app.font_weights(mono);
        if !weights.is_empty() {
            let (_, weight) = app.effective_font(mono);
            let names: Vec<String> =
                weights.iter().map(|&w| crate::fonts::weight_name(w)).collect();
            let selected = weights.iter().position(|&w| w == weight);
            choose = choose.add(
                settings::item::builder("Weight")
                    .description(if mono {
                        "Weight for fixed-width text."
                    } else {
                        "Weight for interface text."
                    })
                    .control(dropdown(names, selected, move |index| {
                        Message::Fonts(FontsMsg::Weight { mono, index })
                    })),
            );
        }
    }
    let hinting = fonts.hinting.unwrap_or(false);
    choose = choose.add(
        settings::item::builder("Crisp text hinting")
            .description(
                "On aligns letters to the pixel grid (sharper, Windows style). Off keeps smooth, \
                 natural letter shapes (macOS style).",
            )
            .control(toggler(hinting).on_toggle(|v| Message::Fonts(FontsMsg::Hinting(v)))),
    );
    col = col.push(choose);

    // Installed fonts (only shown when user-installed fonts exist).
    if !app.installed.is_empty() {
        let mut installed = settings::section().title("Installed fonts");
        for (file, families) in &app.installed {
            installed = installed.add(
                settings::item::builder(families.join(", ")).description(file.clone()).control(
                    button::destructive("Remove")
                        .on_press(Message::Fonts(FontsMsg::Remove(file.clone()))),
                ),
            );
        }
        col = col.push(installed);
    }

    // Font library.
    if app.families.is_empty() {
        col = col.push(text::body("Font library is unavailable."));
    } else {
        let starred = app.starred();
        let (stars, rest) = crate::fonts::listing(&app.families, &starred, false);
        let rest_title = if starred.is_empty() { "All fonts" } else { "More fonts" };
        for (title, group) in [("Favorites", stars), (rest_title, rest)] {
            if group.is_empty() {
                continue;
            }
            let mut section = settings::section().title(title);
            for f in group {
                section = section.add(font_row(f, starred.contains(&f.name)));
            }
            col = col.push(section);
        }
    }

    col = col.push(
        row::with_capacity(1)
            .push(button::standard("Reset fonts").on_press(Message::ResetPage(Page::Fonts))),
    );
    col.into()
}

fn font_row(f: &crate::fonts::Family, is_starred: bool) -> Element<'static, Message> {
    let spacing = cosmic::theme::spacing();
    let mut item = settings::item::builder(f.name.clone());
    if !f.scripts.is_empty() {
        item = item.description(f.scripts.join(" · "));
    }
    item.control(
        row::with_capacity(2)
            .spacing(spacing.space_s)
            .align_y(Alignment::Center)
            .push(
                text::body(crate::fonts::preview(f).to_string())
                    .font(cosmic::font::Font::with_name(f.font_name))
                    .shaping(cosmic::iced::widget::text::Shaping::Advanced),
            )
            .push(
                button::custom(star_icon(is_starred))
                    .class(cosmic::theme::Button::Icon)
                    .padding(spacing.space_xxs)
                    .on_press(Message::Fonts(FontsMsg::Star(f.name.clone()))),
            ),
    )
    .into()
}

fn star_icon(is_starred: bool) -> Element<'static, Message> {
    let colour = move |theme: &cosmic::Theme| cosmic::iced::widget::svg::Style {
        color: Some(if is_starred {
            theme.cosmic().accent_text_color().into()
        } else {
            let (fg, bg) = (theme.cosmic().on_bg_color(), theme.cosmic().primary_container_color());
            let mix = |a: f32, b: f32| a * 0.4 + b * 0.6;
            cosmic::iced::Color::from_rgb(
                mix(fg.red, bg.red),
                mix(fg.green, bg.green),
                mix(fg.blue, bg.blue),
            )
        }),
    };
    cosmic::widget::icon::from_name("insert-star-symbolic")
        .size(16)
        .icon()
        .class(cosmic::theme::Svg::custom(colour))
        .into()
}
