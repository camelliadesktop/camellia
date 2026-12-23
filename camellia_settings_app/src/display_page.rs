// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Settings > Display: scale preset buttons + fine scale slider, screen
//! corners, and screen lock & sleep timeouts.

use camellia_l10n::{fl, format};
use cosmic::Element;
use cosmic::iced::Alignment;
use cosmic::widget::{button, column, row, settings, text};

use crate::page_common::{reset_row, row_item};
use crate::schema::{self, Page};
use crate::{App, Message};

const SCALE_PRESETS: &[f64] = &[1.0, 1.25, 1.35, 1.5, 2.0];

pub fn view(app: &App) -> Element<'_, Message> {
    let spacing = cosmic::theme::spacing();
    let mut col = settings::view_column(Vec::new());
    let current_scale =
        app.config.as_ref().and_then(|d| schema::get_f64(d, "scale.factor")).unwrap_or(1.35);

    // Scale section: preset buttons first (when admin), then the schema rows.
    let mut scale = settings::section().title(fl!("scale"));
    if app.admin {
        let mut presets = row::with_capacity(SCALE_PRESETS.len())
            .spacing(spacing.space_xxs)
            .align_y(Alignment::Center);
        for &factor in SCALE_PRESETS {
            let active = (current_scale - factor).abs() < 0.01;
            let btn = button::text(format::percent_of(factor))
                .on_press(Message::SetNum("scale.factor", factor));
            presets = presets.push(if active {
                btn.class(cosmic::theme::Button::Suggested)
            } else {
                btn.class(cosmic::theme::Button::Standard)
            });
        }
        scale = scale.add(
            settings::item::builder(fl!("quick-scale"))
                .description(fl!("quick-scale-description"))
                .control(column::with_capacity(1).push(presets)),
        );
    } else {
        scale = scale.add(
            settings::item::builder(fl!("quick-scale"))
                .description(fl!("scale-admin-only"))
                .control(text::body(format::percent_of(current_scale))),
        );
    }
    for r in schema::rows_for(Page::Display).filter(|r| r.section == "Scale") {
        scale = scale.add(row_item(app, r));
    }
    col = col.push(scale);

    // Remaining Display sections: Screen, Screen & power.
    for section in schema::sections_for(Page::Display) {
        if section == "Scale" {
            continue;
        }
        let mut s = settings::section().title(schema::section_title(section));
        for r in schema::rows_for(Page::Display).filter(|r| r.section == section) {
            s = s.add(row_item(app, r));
        }
        col = col.push(s);
    }

    col = col.push(reset_row(Page::Display));
    col.into()
}
