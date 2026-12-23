// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Top-level page router: delegates each nav-bar page to its own module
//! (`appearance_page`, `wallpaper_page`, `dock_panel_page`, `display_page`,
//! `fonts_page`, `input_page`, `keyboard_page`, `intl`, `accounts`, `apps`).

use cosmic::Element;
use cosmic::iced::Length;
use cosmic::widget::{column, container, scrollable, text};

use crate::schema::Page;
use crate::{App, Message};

pub fn view(app: &App, page: Page) -> Element<'_, Message> {
    let spacing = cosmic::theme::spacing();
    let body: Element<'_, Message> = match page {
        Page::Appearance => crate::appearance_page::view(app),
        Page::Wallpaper => crate::wallpaper_page::view(app),
        Page::DockPanel => crate::dock_panel_page::view(app),
        Page::Display => crate::display_page::view(app),
        Page::Fonts => crate::fonts_page::view(app),
        Page::Input => crate::input_page::view(app),
        Page::Keyboard => crate::keyboard_page::view(app),
        Page::RegionLanguage => crate::intl::region_view(app),
        Page::DateTime => crate::intl::date_time_view(app),
        Page::Accounts => app.accounts.view().map(Message::Accounts),
        Page::Apps => app.apps.view().map(Message::Apps),
    };
    let mut col = column::with_capacity(3)
        .spacing(spacing.space_m)
        .push(text::title2(page.title()))
        .push(body);
    if let Some(status) = &app.status {
        col = col.push(
            container(text::body(status.clone()))
                .padding(spacing.space_xs)
                .class(cosmic::style::Container::Card),
        );
    }
    scrollable(container(col).padding([spacing.space_s, spacing.space_l]).width(Length::Fill))
        .into()
}
