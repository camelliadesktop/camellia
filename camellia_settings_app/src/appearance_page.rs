// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Settings > Appearance: Light/Dark style, themes, accent colours, interface
//! geometry, and window shadows.

use camellia_l10n::fl;
use cosmic::Element;
use cosmic::iced::{Alignment, Color, Length};
use cosmic::widget::color_picker::ColorPickerUpdate;
use cosmic::widget::{
    button, column, container, dropdown, row, settings, slider, spin_button, text,
};

use crate::drafts::DraftKey;
use crate::page_common::picker_button;
use crate::theme_edit::{self, ColorField};
use crate::{App, Message, PickerKey};

/// Theme, appearance, colour-picker, shadow, tinting, and bar-gap events.
#[derive(Clone, Debug)]
pub enum ThemeMsg {
    SetMode(bool),
    SelectTheme { dark: bool, index: usize },
    Accent(usize),
    ColorClear(ColorField),
    Picker(PickerKey, ColorPickerUpdate),
    ActivePicker(ColorPickerUpdate),
    CloseDrawer,
    Roundness(usize),
    Density(usize),
    ThemeGap { outer: bool, px: u32 },
    ActiveHint(u32),
    ResetCustom,
    ShadowMargin(u32),
    ShadowOffset(i32),
    ShadowOpacity { focused: bool, value: f32 },
    DesktopFollowTheme,
    HintEnabled(bool),
    HintStrength(u32),
    HintAuto,
    BarGap(i32),
}

/// A visual Light / Dark mode selector card, in the style of macOS & GNOME.
fn mode_card(label: String, dark: bool, selected: bool) -> Element<'static, Message> {
    let bg =
        if dark { Color::from_rgb(0.11, 0.11, 0.13) } else { Color::from_rgb(0.93, 0.94, 0.96) };
    let win = if dark { Color::from_rgb(0.18, 0.18, 0.21) } else { Color::from_rgb(1.0, 1.0, 1.0) };
    let bar =
        if dark { Color::from_rgb(0.26, 0.26, 0.30) } else { Color::from_rgb(0.84, 0.86, 0.90) };

    let preview = container(
        column::with_capacity(2)
            .spacing(6)
            .push(
                container(cosmic::widget::space::horizontal())
                    .width(Length::Fill)
                    .height(Length::Fixed(8.0))
                    .class(cosmic::style::Container::custom(move |_| {
                        cosmic::iced::widget::container::Style {
                            background: Some(cosmic::iced::Background::Color(bar)),
                            border: cosmic::iced::Border {
                                radius: 3.0.into(),
                                ..Default::default()
                            },
                            ..Default::default()
                        }
                    })),
            )
            .push(
                container(cosmic::widget::space::horizontal())
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .class(cosmic::style::Container::custom(move |_| {
                        cosmic::iced::widget::container::Style {
                            background: Some(cosmic::iced::Background::Color(win)),
                            border: cosmic::iced::Border {
                                radius: 4.0.into(),
                                ..Default::default()
                            },
                            ..Default::default()
                        }
                    })),
            ),
    )
    .width(Length::Fixed(108.0))
    .height(Length::Fixed(66.0))
    .padding(8)
    .class(cosmic::style::Container::custom(move |theme| {
        cosmic::iced::widget::container::Style {
            background: Some(cosmic::iced::Background::Color(bg)),
            border: cosmic::iced::Border {
                radius: theme.cosmic().radius_s().into(),
                width: if selected { 2.5 } else { 1.0 },
                color: if selected {
                    theme.cosmic().accent_color().into()
                } else {
                    theme.cosmic().bg_divider().into()
                },
            },
            ..Default::default()
        }
    }));

    let card_button = button::custom(preview)
        .on_press(Message::Theme(ThemeMsg::SetMode(dark)))
        .class(cosmic::theme::Button::Transparent)
        .padding(2);

    column::with_capacity(2)
        .spacing(6)
        .align_x(Alignment::Center)
        .push(card_button)
        .push(if selected { text::heading(label) } else { text::body(label) })
        .into()
}

pub fn view(app: &App) -> Element<'_, Message> {
    let spacing = cosmic::theme::spacing();
    let mut col = settings::view_column(Vec::new());
    let prefer_dark = app.theme.as_ref().map(|t| t.is_dark).unwrap_or(true);

    // Style & theme.
    let mut mode = settings::section().title(fl!("style"));
    let cards = row::with_capacity(2)
        .spacing(spacing.space_m)
        .push(mode_card(fl!("light"), false, !prefer_dark))
        .push(mode_card(fl!("dark"), true, prefer_dark));
    mode = mode.add(settings::item::builder(fl!("appearance")).control(cards));
    for dark in [true, false] {
        let names: Vec<String> =
            app.themes.iter().filter(|(_, d)| *d == dark).map(|(n, _)| n.clone()).collect();
        let current = app
            .theme
            .as_ref()
            .map(|t| if dark { t.dark_name.clone() } else { t.light_name.clone() });
        let selected = current.and_then(|c| names.iter().position(|n| *n == c));
        let label = if dark { fl!("dark-theme") } else { fl!("light-theme") };
        let shown: Vec<String> = names.iter().map(|n| crate::labels::theme_label(n)).collect();
        mode = mode.add(settings::item(
            label,
            dropdown(shown, selected, move |index| {
                Message::Theme(ThemeMsg::SelectTheme { dark, index })
            }),
        ));
    }
    col = col.push(mode);

    // Colours & Interface.
    if let Some(b) = &app.builder {
        let mut colours = settings::section().title(fl!("colours"));
        let swatches = theme_edit::accent_swatches(b);
        let current = theme_edit::effective_accent(b);
        let mut swatch_row = row::with_capacity(swatches.len()).spacing(spacing.space_xxs);
        for (i, s) in swatches.iter().enumerate() {
            let c = Color::from_rgba(s.color.red, s.color.green, s.color.blue, 1.0);
            let selected = theme_edit::hex3(cosmic_theme::palette::Srgb::new(
                s.color.red,
                s.color.green,
                s.color.blue,
            )) == theme_edit::hex3(current);
            let chip = container(text::body(if selected { "✓" } else { " " }))
                .width(Length::Fixed(28.0))
                .height(Length::Fixed(28.0))
                .center_x(Length::Fixed(28.0))
                .center_y(Length::Fixed(28.0))
                .class(cosmic::style::Container::custom(move |theme| {
                    cosmic::iced::widget::container::Style {
                        background: Some(cosmic::iced::Background::Color(c)),
                        border: cosmic::iced::Border {
                            radius: theme.cosmic().radius_xl().into(),
                            width: if selected { 2.0 } else { 0.0 },
                            color: theme.cosmic().on_bg_color().into(),
                        },
                        ..Default::default()
                    }
                }));
            swatch_row = swatch_row.push(
                button::custom(chip)
                    .on_press(Message::Theme(ThemeMsg::Accent(i)))
                    .class(cosmic::theme::Button::Transparent),
            );
        }
        colours = colours.add(settings::item::builder(fl!("accent-colour")).control(swatch_row));
        for field in [
            ColorField::Accent,
            ColorField::BgColor,
            ColorField::PrimaryContainerBg,
            ColorField::TextTint,
            ColorField::WindowHint,
        ] {
            let key = PickerKey::Field(field);
            let control = row::with_capacity(2)
                .spacing(spacing.space_xxs)
                .align_y(Alignment::Center)
                .push(picker_button(app, key))
                .push(
                    button::standard(fl!("auto"))
                        .on_press(Message::Theme(ThemeMsg::ColorClear(field))),
                );
            colours = colours.add(settings::item(key.title(), control));
        }
        col = col.push(colours);

        // Interface geometry.
        let mut style = settings::section().title(fl!("interface"));
        style = style.add(settings::item(
            fl!("corner-style"),
            dropdown(theme_edit::roundness_labels(), theme_edit::roundness_index(b), |i| {
                Message::Theme(ThemeMsg::Roundness(i))
            }),
        ));
        style = style.add(settings::item(
            fl!("density"),
            dropdown(theme_edit::density_labels(), theme_edit::density_index(b), |i| {
                Message::Theme(ThemeMsg::Density(i))
            }),
        ));
        let (outer, inner) = b.gaps;
        style = style.add(settings::item(
            fl!("outer-gap"),
            spin_button(format!("{outer}px"), outer, 1, 0, 64, |px| {
                Message::Theme(ThemeMsg::ThemeGap { outer: true, px })
            }),
        ));
        style = style.add(settings::item(
            fl!("inner-gap"),
            spin_button(format!("{inner}px"), inner, 1, 0, 64, |px| {
                Message::Theme(ThemeMsg::ThemeGap { outer: false, px })
            }),
        ));
        style = style.add(
            settings::item::builder(fl!("active-outline"))
                .description(fl!("active-outline-description"))
                .control(spin_button(
                    format!("{}px", b.active_hint),
                    b.active_hint,
                    1,
                    0,
                    16,
                    |px| Message::Theme(ThemeMsg::ActiveHint(px)),
                )),
        );
        let customized = app.theme.as_ref().map(|t| t.customized).unwrap_or(false);
        style =
            style.add(
                settings::item::builder(fl!("theme-overrides"))
                    .description(if customized {
                        fl!("theme-overridden")
                    } else {
                        fl!("theme-default")
                    })
                    .control(button::standard(fl!("reset-to-theme")).on_press_maybe(
                        customized.then_some(Message::Theme(ThemeMsg::ResetCustom)),
                    )),
            );
        col = col.push(style);
    }

    // Window shadows.
    if let Some(t) = &app.theme {
        let sh = t.chrome.shadow.clone().unwrap_or_default();
        let mut shadows = settings::section().title(fl!("window-shadows"));
        let margin = sh.margin.unwrap_or(24);
        shadows = shadows.add(settings::item(
            fl!("shadow-size"),
            spin_button(format!("{margin}px"), margin, 1, 0, 64, |m| {
                Message::Theme(ThemeMsg::ShadowMargin(m))
            }),
        ));
        let offset = sh.offset_y.unwrap_or(4);
        shadows = shadows.add(settings::item(
            fl!("shadow-offset"),
            spin_button(format!("{offset}px"), offset, 1, -32, 32, |o| {
                Message::Theme(ThemeMsg::ShadowOffset(o))
            }),
        ));
        for (focused, label) in [(true, fl!("active-window")), (false, fl!("inactive-windows"))] {
            let key = DraftKey::ShadowOpacity(focused);
            let published = if focused {
                sh.opacity_focused.unwrap_or(0.72)
            } else {
                sh.opacity_unfocused.unwrap_or(0.55)
            };
            let v = app.drafts.get(key).unwrap_or(published);
            shadows = shadows.add(settings::item(
                label,
                row::with_capacity(2)
                    .spacing(spacing.space_xs)
                    .align_y(Alignment::Center)
                    .push(text::body(camellia_l10n::format::percent(v)).width(Length::Fixed(48.0)))
                    .push(
                        slider(0.0..=1.0f32, v, move |value| Message::Draft(key, value))
                            .on_release(Message::Commit(key))
                            .step(0.01_f32)
                            .width(Length::Fixed(220.0)),
                    ),
            ));
        }
        shadows = shadows
            .add(settings::item(fl!("shadow-colour"), picker_button(app, PickerKey::Shadow)));
        col = col.push(shadows);
    }

    // Reset all settings confirmation bar.
    let mut resets = row::with_capacity(3).spacing(spacing.space_xs);
    if app.confirm_reset {
        resets = resets.push(text::body(fl!("reset-all-question")));
        resets = resets.push(
            button::destructive(fl!("reset-everything")).on_press(Message::ConfirmResetAll(true)),
        );
        resets =
            resets.push(button::standard(fl!("cancel")).on_press(Message::ConfirmResetAll(false)));
    } else {
        resets = resets.push(button::standard(fl!("reset-all")).on_press(Message::ResetAll));
    }
    col = col.push(resets);
    col.into()
}
