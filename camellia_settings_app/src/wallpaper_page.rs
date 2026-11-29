// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Settings > Wallpaper & Desktop: GNOME-style unified light/dark wallpaper
//! grid, wallpaper fit, desktop colour, subtle wallpaper tinting, workspaces,
//! motion, and app launcher.

use cosmic::Element;
use cosmic::iced::{Alignment, Color, Length};
use cosmic::widget::{button, column, container, row, settings, spin_button, text, toggler};

use crate::page_common::{picker_button, reset_row, row_item};
use crate::schema::{self, Page};
use crate::{App, Message, PickerKey};

pub fn view(app: &App) -> Element<'_, Message> {
    let spacing = cosmic::theme::spacing();
    let mut col = settings::view_column(Vec::new());

    // Unified GNOME-style wallpaper grid + Fit row.
    let mut wall = settings::section().title("Wallpaper");
    wall = wall.add(unified_wallpaper_grid(app));
    for r in schema::rows_for(Page::Wallpaper).filter(|r| r.section == "Wallpaper") {
        wall = wall.add(row_item(app, r));
    }
    col = col.push(wall);

    // Desktop colour & subtle wallpaper tinting.
    if let Some(t) = &app.theme {
        let mut desk = settings::section().title("Background & tinting");
        desk = desk.add(
            settings::item::builder("Solid desktop colour")
                .description("Shown behind transparent areas or when no wallpaper is selected.")
                .control(
                    row::with_capacity(2)
                        .spacing(spacing.space_xxs)
                        .align_y(Alignment::Center)
                        .push(picker_button(app, PickerKey::Desktop))
                        .push(button::standard("Follow theme").on_press(Message::Theme(
                            crate::appearance_page::ThemeMsg::DesktopFollowTheme,
                        ))),
                ),
        );
        let on = t.hint.enabled.unwrap_or(true);
        let pct = (t.hint.strength.unwrap_or(0.03) * 100.0).round() as u32;
        desk = desk.add(
            settings::item::builder("Tint windows with wallpaper")
                .description("Subtly blends your wallpaper's colour into surfaces and menus.")
                .control(toggler(on).on_toggle(|v| {
                    Message::Theme(crate::appearance_page::ThemeMsg::HintEnabled(v))
                })),
        );
        desk = desk.add(settings::item::builder("Tint strength").control(spin_button(
            format!("{pct}%"),
            pct,
            1,
            0,
            30,
            |p| Message::Theme(crate::appearance_page::ThemeMsg::HintStrength(p)),
        )));
        desk =
            desk.add(
                settings::item::builder("Tint colour")
                    .description("Auto samples your current wallpaper.")
                    .control(
                        row::with_capacity(2)
                            .spacing(spacing.space_xxs)
                            .align_y(Alignment::Center)
                            .push(picker_button(app, PickerKey::Hint))
                            .push(button::standard("Auto").on_press(Message::Theme(
                                crate::appearance_page::ThemeMsg::HintAuto,
                            ))),
                    ),
            );
        col = col.push(desk);
    }

    // Remaining schema sections: Desktop, Motion, Launcher.
    for section in schema::sections_for(Page::Wallpaper) {
        if section == "Wallpaper" {
            continue;
        }
        let mut s = settings::section().title(section);
        for r in schema::rows_for(Page::Wallpaper).filter(|r| r.section == section) {
            s = s.add(row_item(app, r));
        }
        col = col.push(s);
    }

    col = col.push(reset_row(Page::Wallpaper));
    col.into()
}

/// GNOME-style unified wallpaper grid: one card per paired light/dark
/// wallpaper (pre-rendered vertical split, light left / dark right) plus
/// standalone wallpapers and Solid colour.
fn unified_wallpaper_grid(app: &App) -> Element<'_, Message> {
    const CHIP_W: f32 = 144.0;
    const CHIP_H: f32 = 81.0;
    let spacing = cosmic::theme::spacing();
    let active_dark = app.theme.as_ref().map(|t| t.is_dark).unwrap_or(true);
    let dark_sel = app
        .config
        .as_ref()
        .and_then(|d| schema::get_string(d, schema::WALLPAPER_DARK_PATH))
        .unwrap_or_default();
    let light_sel = app
        .config
        .as_ref()
        .and_then(|d| schema::get_string(d, schema::WALLPAPER_LIGHT_PATH))
        .unwrap_or_default();
    let active_sel = if active_dark { &dark_sel } else { &light_sel };

    let desktop = app
        .theme
        .as_ref()
        .and_then(|t| t.chrome.desktop_bg.as_ref())
        .map(|c| Color::from_rgba(c.r, c.g, c.b, 1.0))
        .unwrap_or(Color::from_rgb(0.2, 0.2, 0.22));

    fn card<'a>(content: Element<'a, Message>, selected: bool) -> Element<'a, Message> {
        container(content)
            .width(Length::Fixed(CHIP_W))
            .height(Length::Fixed(CHIP_H))
            .padding(2)
            .class(cosmic::style::Container::custom(move |theme| {
                cosmic::iced::widget::container::Style {
                    border: cosmic::iced::Border {
                        radius: theme.cosmic().radius_s().into(),
                        width: if selected { 3.0 } else { 1.0 },
                        color: if selected {
                            theme.cosmic().accent_color().into()
                        } else {
                            theme.cosmic().bg_divider().into()
                        },
                    },
                    ..Default::default()
                }
            }))
            .into()
    }

    let choices = camellia_wallpapers::grouped(&app.wallpapers);
    let mut chips: Vec<Element<'_, Message>> = Vec::with_capacity(choices.len() + 1);

    let none_selected = active_sel.is_empty();
    let none_box = container(text::caption("Solid colour"))
        .width(Length::Fill)
        .height(Length::Fill)
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .class(cosmic::style::Container::custom(move |theme| {
            cosmic::iced::widget::container::Style {
                background: Some(cosmic::iced::Background::Color(desktop)),
                border: cosmic::iced::Border {
                    radius: theme.cosmic().radius_xs().into(),
                    ..Default::default()
                },
                ..Default::default()
            }
        }));
    chips.push(
        button::custom(card(none_box.into(), none_selected))
            .on_press(Message::WallpaperChoice { dark: None, light: None })
            .class(cosmic::theme::Button::Transparent)
            .padding(0)
            .into(),
    );

    let mut active_caption: Option<String> = None;
    for choice in &choices {
        let selected = choice.is_selected(&dark_sel, &light_sel, active_dark);
        if selected {
            active_caption = Some(if choice.credit().is_empty() {
                choice.title().to_string()
            } else {
                format!("{} — {}", choice.title(), choice.credit())
            });
        }
        let thumb = cosmic::widget::image(cosmic::widget::image::Handle::from_path(
            choice.thumb_path(camellia_wallpapers::WALLPAPERS_DIR),
        ))
        .width(Length::Fill)
        .height(Length::Fill)
        .content_fit(cosmic::iced::ContentFit::Cover);
        let msg = match choice {
            camellia_wallpapers::WallpaperChoice::Paired { dark, light } => {
                Message::WallpaperChoice {
                    dark: Some(dark.name.clone()),
                    light: Some(light.name.clone()),
                }
            }
            camellia_wallpapers::WallpaperChoice::Single(e) => match e.variant.as_str() {
                "dark" => Message::WallpaperChoice { dark: Some(e.name.clone()), light: None },
                "light" => Message::WallpaperChoice { dark: None, light: Some(e.name.clone()) },
                _ => Message::WallpaperChoice {
                    dark: Some(e.name.clone()),
                    light: Some(e.name.clone()),
                },
            },
        };
        chips.push(
            button::custom(card(thumb.into(), selected))
                .on_press(msg)
                .class(cosmic::theme::Button::Transparent)
                .padding(0)
                .into(),
        );
    }

    let caption = active_caption.unwrap_or_else(|| {
        if app.wallpapers.is_empty() {
            "No bundled wallpapers available.".to_string()
        } else {
            "Solid desktop colour".to_string()
        }
    });

    column::with_capacity(3)
        .spacing(spacing.space_xs)
        .push(text::caption("Split thumbnails automatically adapt between light and dark mode."))
        .push(cosmic::widget::flex_row(chips).spacing(spacing.space_xs))
        .push(text::caption(caption))
        .into()
}
