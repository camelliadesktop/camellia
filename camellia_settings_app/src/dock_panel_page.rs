// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Settings > Dock & Panel: visual dock position cards, dock sizing and
//! auto-hide, top bar opacity & menu gap, and panel applets.

use camellia_l10n::fl;
use cosmic::Element;
use cosmic::iced::{Alignment, Length};
use cosmic::widget::{button, column, container, row, settings, spin_button, text, toggler};

use crate::page_common::{reset_row, row_item};
use crate::schema::{self, Page};
use crate::{App, Message};

/// An icon button's width (a 16-pixel icon in its padding), for the gap
/// where an arrow is left out.
const ARROW_WIDTH: f32 = 32.0;

/// Visual screen-edge card for picking the dock's position (Left / Bottom / Right).
fn dock_position_card(
    label: String,
    pos_index: usize,
    edge: &'static str,
    selected: bool,
) -> Element<'static, Message> {
    let pill = |w: Length, h: Length| {
        container(cosmic::widget::space::horizontal()).width(w).height(h).class(
            cosmic::style::Container::custom(move |theme| cosmic::iced::widget::container::Style {
                background: Some(cosmic::iced::Background::Color(if selected {
                    theme.cosmic().accent_color().into()
                } else {
                    theme.cosmic().on_bg_color().into()
                })),
                border: cosmic::iced::Border { radius: 4.0.into(), ..Default::default() },
                ..Default::default()
            }),
        )
    };

    let inner: Element<'static, Message> = match edge {
        "left" => container(pill(Length::Fixed(8.0), Length::Fixed(34.0)))
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Alignment::Start)
            .align_y(Alignment::Center)
            .into(),
        "right" => container(pill(Length::Fixed(8.0), Length::Fixed(34.0)))
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Alignment::End)
            .align_y(Alignment::Center)
            .into(),
        _ => container(pill(Length::Fixed(48.0), Length::Fixed(8.0)))
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Alignment::Center)
            .align_y(Alignment::End)
            .into(),
    };

    let screen =
        container(inner).width(Length::Fixed(88.0)).height(Length::Fixed(54.0)).padding(6).class(
            cosmic::style::Container::custom(move |theme| cosmic::iced::widget::container::Style {
                background: Some(cosmic::iced::Background::Color(
                    theme.cosmic().primary_container_color().into(),
                )),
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
            }),
        );

    let card = button::custom(screen)
        .on_press(Message::SetEnum("dock.position", pos_index))
        .class(cosmic::theme::Button::Transparent)
        .padding(2);

    // Beside the button, not in it: the Transparent class hides its text.
    column::with_capacity(2)
        .spacing(4)
        .align_x(Alignment::Center)
        .push(card)
        .push(if selected { text::heading(label) } else { text::body(label) })
        .into()
}

pub fn view(app: &App) -> Element<'_, Message> {
    let spacing = cosmic::theme::spacing();
    let mut col = settings::view_column(Vec::new());
    let current_pos = app
        .config
        .as_ref()
        .and_then(|d| schema::get_string(d, "dock.position"))
        .unwrap_or_else(|| "bottom".into());

    // Dock section with visual position cards in place of the position dropdown.
    let mut dock = settings::section().title(fl!("dock"));
    for r in schema::rows_for(Page::DockPanel).filter(|r| r.section == "Dock") {
        if r.path == "dock.position" {
            // DOCK_POSITIONS = ["bottom", "left", "right"] -> display Left, Bottom, Right.
            let cards = row::with_capacity(3)
                .spacing(spacing.space_s)
                .push(dock_position_card(fl!("left"), 1, "left", current_pos == "left"))
                .push(dock_position_card(fl!("bottom"), 0, "bottom", current_pos == "bottom"))
                .push(dock_position_card(fl!("right"), 2, "right", current_pos == "right"));
            dock = dock.add(settings::item::builder(fl!("dock-position")).control(cards));
        } else {
            dock = dock.add(row_item(app, r));
        }
    }
    col = col.push(dock);

    // Panel section (top bar opacity + menu gap).
    let mut panel = settings::section().title(fl!("top-bar"));
    for r in schema::rows_for(Page::DockPanel).filter(|r| r.section == "Panel") {
        panel = panel.add(row_item(app, r));
    }
    if let Some(t) = &app.theme {
        let gap = t.chrome.bar_menu_gap.unwrap_or(6);
        panel = panel.add(
            settings::item::builder(fl!("menu-spacing"))
                .description(fl!("menu-spacing-description"))
                .control(spin_button(format!("{gap}px"), gap, 1, 0, 32, |px| {
                    Message::Theme(crate::appearance_page::ThemeMsg::BarGap(px))
                })),
        );
    }
    col = col.push(panel);

    col = col.push(applets_section(app));
    col = col.push(reset_row(Page::DockPanel));
    col.into()
}

fn applets_section(app: &App) -> Element<'_, Message> {
    let spacing = cosmic::theme::spacing();
    let mut s = settings::section().title(fl!("panel-applets"));
    for (zone, rows) in app.applet_rows() {
        s = s.add(text::heading(zone.title()));
        for r in rows {
            let mut controls =
                row::with_capacity(3).spacing(spacing.space_xxs).align_y(Alignment::Center);
            for (can, up, icon) in
                [(r.up, true, "go-up-symbolic"), (r.down, false, "go-down-symbolic")]
            {
                let arrow: Element<'_, Message> = if r.on && can {
                    button::icon(cosmic::widget::icon::from_name(icon).size(16))
                        .on_press(Message::AppletShift(r.name.clone(), up))
                        .into()
                } else {
                    cosmic::widget::space::horizontal().width(Length::Fixed(ARROW_WIDTH)).into()
                };
                controls = controls.push(arrow);
            }
            let name = r.name.clone();
            controls = controls
                .push(toggler(r.on).on_toggle(move |on| Message::AppletOn(name.clone(), on)));
            s = s.add(settings::item(r.title, controls));
        }
    }
    s = s.add(text::caption(fl!("applets-note")));
    s.into()
}
