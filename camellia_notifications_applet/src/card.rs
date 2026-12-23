// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! The toast card (E5 §4.2): what one sticky popup draws.
//!
//! Its surface is transcribed from libcosmic's `applet::popup_container`, as
//! the panel's system menu and the clock's date popup are -- `background.base`,
//! its `on` for text and icons, a one-pixel divider border and **`radius_m`**,
//! which is what the window manager cuts the popup's drop shadow at (E2 §14:
//! anything else leaves C6 §10's crescent at every corner).

use crate::Message;
use crate::stack::{self, Notice, Urgency};
use camellia_l10n::fl;
use cosmic::Element;
use cosmic::iced::{Alignment, Length};
use cosmic::widget::{button, column, container, icon, mouse_area, row, text};

/// The close (x) button on a card's header and a history row.
///
/// libcosmic's `extra_small()` icon button pads by `space_xxs` (8) on every
/// side: 32 px tall around a 16 px icon. The header row is 24
/// (`stack::HEADER_HEIGHT`, what the card was sized for before it is laid
/// out), so the button was squeezed and the glyph cropped to the few rows
/// above its centre -- an x drawn as a small "v". `space_xxxs` (4) makes the
/// button exactly 24, the icon whole.
pub fn close_button<'a>(on_press: Message) -> Element<'a, Message> {
    button::icon(icon::from_name("window-close-symbolic").size(16))
        .extra_small()
        .padding(cosmic::theme::spacing().space_xxxs)
        .on_press(on_press)
        .class(cosmic::theme::Button::Icon)
        .into()
}

pub fn view(n: &Notice) -> Element<'_, Message> {
    let spacing = cosmic::theme::spacing();

    // Header: app icon, app name, close. A LOW card has no icon column.
    let mut header = row![].spacing(spacing.space_xs).align_y(Alignment::Center);
    if n.urgency != Urgency::Low && !n.app_icon.is_empty() {
        header = header.push(icon::from_name(n.app_icon.as_str()).size(16));
    }
    let app = if n.app_name.is_empty() { fl!("notification") } else { n.app_name.clone() };
    header = header.push(text::caption(app).width(Length::Fill));
    header = header.push(close_button(Message::Dismiss(n.id)));

    // Explicit row heights and gaps, the same numbers `stack::card_height`
    // adds up -- the card was sized before this was laid out.
    let mut body = column![
        // `center_y(Fill)` would set the height to Fill, which inside an
        // autosized card measures as the card's *maximum* (§26.2's rule:
        // the autosized axis must be Shrink).
        container(header).height(Length::Fixed(24.0)).align_y(Alignment::Center),
        container(text::heading(n.summary.as_str())).height(Length::Fixed(24.0)),
    ]
    .spacing(stack::ROW_GAP_PX as f32);
    if !n.body.trim().is_empty() {
        body = body.push(text::body(n.body.as_str()).line_height(
            cosmic::iced::widget::text::LineHeight::Absolute(cosmic::iced::Pixels(
                stack::BODY_LINE_PX as f32,
            )),
        ));
    }
    let buttons: Vec<Element<'_, Message>> = n
        .button_actions()
        .map(|(key, label)| {
            button::standard(label.as_str()).on_press(Message::Invoke(n.id, key.clone())).into()
        })
        .collect();
    if !buttons.is_empty() {
        body = body.push(
            cosmic::widget::Row::with_children(buttons)
                .spacing(spacing.space_xs)
                .align_y(Alignment::Center),
        );
    }

    // A CRITICAL card wears an accent rule down its left edge -- **inside**
    // the padding, with its own small radius: the card's rounded border is a
    // style, not a clip, so a rule at the very edge pokes out past the
    // corners (seen on the first device pass).
    let critical = n.urgency == Urgency::Critical;
    let mut content = row![].spacing(spacing.space_xs).align_y(Alignment::Start);
    if critical {
        content = content.push(
            container(cosmic::widget::space::vertical().height(Length::Fill))
                .width(Length::Fixed(4.0))
                // The rule spans the text beside it; a `Fill` here would be
                // the card's maximum under autosize.
                .height(Length::Fixed(24.0 + stack::ROW_GAP_PX as f32 + 24.0))
                .class(cosmic::style::Container::custom(|theme| {
                    let cosmic = theme.cosmic();
                    cosmic::iced::widget::container::Style {
                        background: Some(cosmic::iced::Background::Color(
                            cosmic.accent_color().into(),
                        )),
                        border: cosmic::iced::Border {
                            radius: cosmic.corner_radii.radius_xs.into(),
                            ..Default::default()
                        },
                        ..Default::default()
                    }
                })),
        );
    }
    content = content.push(container(body).width(Length::Fill));
    let content = container(content).padding(stack::CARD_PADDING_PX as f32).width(Length::Fill);

    // Autosized in height (E4 §14): `stack::card_height` is the size the
    // toast opens at and the stack's arithmetic; the card's true height is
    // this container's, which the toolkit asks the window manager for.
    let surface = container(content).width(Length::Fill).class(popup_surface());
    let surface = cosmic::widget::autosize::autosize(
        surface,
        cosmic::iced::core::widget::Id::new(format!("camellia-toast-autosize-{}", n.id)),
    )
    .auto_width(false)
    .max_height(stack::MAX_CARD_HEIGHT_PX as f32);

    // The body click: the `default` action when the sender declared one,
    // else a dismissal (design decision 6). **On release**, as every button
    // in the toolkit acts -- acting on the press dismissed the card while
    // the button was still down, which is the §14.8 hazard's trigger.
    // Enter/leave pause the daemon's expiry timer; the buttons above take
    // their own presses first.
    mouse_area(surface)
        .on_release(if n.has_default_action() {
            Message::Invoke(n.id, crate::stack::DEFAULT_ACTION_KEY.to_string())
        } else {
            Message::Dismiss(n.id)
        })
        .on_enter(Message::Hover(n.id, true))
        .on_exit(Message::Hover(n.id, false))
        .into()
}

/// The popover surface every popup of this applet wears -- the card and the
/// history alike: `background.base`, its `on` for text and icons, a
/// one-pixel divider border, and **`radius_m`**, the radius the window
/// manager cuts the popup's shadow at.
pub fn popup_surface() -> cosmic::style::Container<'static> {
    cosmic::style::Container::custom(|theme| {
        let cosmic = theme.cosmic();
        let surface = cosmic.background(theme.transparent);
        cosmic::iced::widget::container::Style {
            icon_color: Some(cosmic::iced::Color::from(surface.on)),
            text_color: Some(cosmic::iced::Color::from(surface.on)),
            background: Some(cosmic::iced::Background::Color(cosmic::iced::Color::from(
                surface.base,
            ))),
            border: cosmic::iced::Border {
                radius: cosmic.corner_radii.radius_m.into(),
                width: 1.0,
                color: cosmic::iced::Color::from(surface.divider),
            },
            shadow: Default::default(),
            snap: true,
        }
    })
}
