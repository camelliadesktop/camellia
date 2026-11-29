// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Settings > Display: scale preset buttons + fine scale slider, screen
//! corners, and screen lock & sleep timeouts.

use cosmic::Element;
use cosmic::iced::Alignment;
use cosmic::widget::{button, column, row, settings, text};

use crate::page_common::{reset_row, row_item};
use crate::schema::{self, Page};
use crate::{App, Message};

const SCALE_PRESETS: &[(f64, &str)] =
    &[(1.0, "100%"), (1.25, "125%"), (1.35, "135%"), (1.5, "150%"), (2.0, "200%")];

pub fn view(app: &App) -> Element<'_, Message> {
    let spacing = cosmic::theme::spacing();
    let mut col = settings::view_column(Vec::new());
    let current_scale =
        app.config.as_ref().and_then(|d| schema::get_f64(d, "scale.factor")).unwrap_or(1.35);

    // Scale section: preset buttons first (when admin), then the schema rows.
    let mut scale = settings::section().title("Scale");
    if app.admin {
        let mut presets = row::with_capacity(SCALE_PRESETS.len())
            .spacing(spacing.space_xxs)
            .align_y(Alignment::Center);
        for &(factor, label) in SCALE_PRESETS {
            let active = (current_scale - factor).abs() < 0.01;
            let btn = button::text(label).on_press(Message::SetNum("scale.factor", factor));
            presets = presets.push(if active {
                btn.class(cosmic::theme::Button::Suggested)
            } else {
                btn.class(cosmic::theme::Button::Standard)
            });
        }
        scale = scale.add(
            settings::item::builder("Quick scale")
                .description("Common display sizes. Takes effect on your next sign-in.")
                .control(column::with_capacity(1).push(presets)),
        );
    } else {
        scale = scale.add(
            settings::item::builder("Quick scale")
                .description("Only an administrator can change display scaling.")
                .control(text::body(format!("{:.0}%", current_scale * 100.0))),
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
        let mut s = settings::section().title(section);
        for r in schema::rows_for(Page::Display).filter(|r| r.section == section) {
            s = s.add(row_item(app, r));
        }
        col = col.push(s);
    }

    col = col.push(reset_row(Page::Display));
    col.into()
}
