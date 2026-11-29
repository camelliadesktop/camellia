// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Shared Settings page building blocks: schema-driven row controls, colour
//! picker buttons, reset footers, and Apply/Revert bars.

use cosmic::Element;
use cosmic::iced::{Alignment, Length};
use cosmic::widget::{button, column, dropdown, row, settings, slider, spin_button, text, toggler};

use crate::drafts::DraftKey;
use crate::schema::{self, Kind, Page, Row};
use crate::{App, Message, PickerKey};

/// The swatch button that opens libcosmic's colour picker for `key` in the
/// context drawer.
pub fn picker_button(app: &App, key: PickerKey) -> Element<'_, Message> {
    match app.picker(key) {
        Some(model) => model
            .picker_button(
                move |u| Message::Theme(crate::appearance_page::ThemeMsg::Picker(key, u)),
                None,
            )
            .width(Length::Fixed(64.0))
            .height(Length::Fixed(32.0))
            .into(),
        None => text::caption("...").into(),
    }
}

/// A row's control from the document's current value.
pub fn control<'a>(app: &'a App, r: &'static Row) -> Element<'a, Message> {
    let doc = app.config.as_ref();
    match r.kind {
        Kind::Bool => {
            let v = doc.and_then(|d| schema::get_bool(d, r.path)).unwrap_or(false);
            toggler(v).on_toggle(move |on| Message::SetBool(r.path, on)).into()
        }
        Kind::U32 { .. } if r.path == "input.double_click_ms" => {
            let ms = doc.and_then(|d| schema::get_f64(d, r.path)).unwrap_or(400.0) as u32;
            let stops = &schema::DOUBLE_CLICK_STOPS;
            let idx = stops
                .iter()
                .enumerate()
                .min_by_key(|(_, (v, _))| (*v as i64 - ms as i64).abs())
                .map(|(i, _)| i as u8)
                .unwrap_or(1);
            row::with_capacity(2)
                .spacing(cosmic::theme::spacing().space_xs)
                .align_y(Alignment::Center)
                .push(
                    text::body(format!("{} ({ms} ms)", stops[idx as usize].1))
                        .width(Length::Fixed(140.0)),
                )
                .push(
                    slider(0u8..=2, idx, Message::DoubleClickStop)
                        .step(1u8)
                        .width(Length::Fixed(160.0)),
                )
                .into()
        }
        Kind::U32 { min, max, step } => {
            let v = doc.and_then(|d| schema::get_f64(d, r.path)).unwrap_or(min as f64) as u32;
            spin_button(
                format!("{}{}", v, if r.unit.is_empty() { "" } else { r.unit }),
                v,
                step,
                min,
                max,
                move |n| Message::SetNum(r.path, n as f64),
            )
            .into()
        }
        Kind::F32 { min, max, step } => {
            let key = DraftKey::Config(r.path);
            let v = app.drafts.get(key).unwrap_or_else(|| {
                doc.and_then(|d| schema::get_f64(d, r.path)).unwrap_or(min as f64) as f32
            });
            let label = format!("{v:.2}{}", r.unit);
            row::with_capacity(2)
                .spacing(cosmic::theme::spacing().space_xs)
                .align_y(Alignment::Center)
                .push(text::body(label).width(Length::Fixed(72.0)))
                .push(
                    slider(min..=max, v, move |x| Message::Draft(key, x))
                        .on_release(Message::Commit(key))
                        .step(step)
                        .width(Length::Fixed(220.0)),
                )
                .into()
        }
        Kind::AutoF32 { min, max, step } => {
            let key = DraftKey::Config(r.path);
            let pinned = doc.and_then(|d| schema::get_f64(d, r.path)).map(|v| v as f32);
            let draft = app.drafts.get(key);
            let v = draft.or(pinned).unwrap_or_else(|| app.auto_value(r.path)).clamp(min, max);
            let label = if draft.is_none() && pinned.is_none() {
                format!("Auto ({:.0}%)", v * 100.0)
            } else {
                format!("{:.0}%", v * 100.0)
            };
            let slider_row = row::with_capacity(2)
                .spacing(cosmic::theme::spacing().space_xs)
                .align_y(Alignment::Center)
                .push(text::body(label).width(Length::Fixed(96.0)))
                .push(
                    slider(min..=max, v, move |x| Message::Draft(key, x))
                        .on_release(Message::Commit(key))
                        .step(step)
                        .width(Length::Fixed(220.0)),
                );
            let mut controls = column::with_capacity(2)
                .spacing(cosmic::theme::spacing().space_xxs)
                .align_x(Alignment::End)
                .push(slider_row);
            if pinned.is_some() {
                controls =
                    controls.push(button::standard("Auto").on_press(Message::SetAuto(r.path)));
            }
            controls.into()
        }
        Kind::Enum(options) => {
            let current = doc.and_then(|d| schema::get_string(d, r.path));
            let selected = current.and_then(|c| options.iter().position(|o| *o == c));
            let shown: Vec<String> =
                options.iter().map(|o| crate::labels::option_label(o)).collect();
            dropdown(shown, selected, move |i| Message::SetEnum(r.path, i)).into()
        }
    }
}

pub fn row_item<'a>(app: &'a App, r: &'static Row) -> Element<'a, Message> {
    let mut desc = r.description.to_string();
    if !app.admin && schema::is_machine_key(r.path) {
        if !desc.is_empty() {
            desc.push(' ');
        }
        desc.push_str("Only an administrator can change this.");
        return settings::item::builder(r.label)
            .description(desc)
            .control(text::body(read_only_value(app, r)))
            .into();
    }
    if !r.live {
        if !desc.is_empty() {
            desc.push(' ');
        }
        if !desc.contains("sign-in") && !desc.contains("session") {
            desc.push_str("Takes effect on your next sign-in.");
        }
    }
    let item = settings::item::builder(r.label);
    if desc.is_empty() {
        item.control(control(app, r)).into()
    } else {
        item.description(desc).control(control(app, r)).into()
    }
}

pub fn read_only_value(app: &App, r: &'static Row) -> String {
    let doc = app.config.as_ref();
    match r.kind {
        Kind::Enum(_) => doc
            .and_then(|d| schema::get_string(d, r.path))
            .map(|v| crate::labels::option_label(&v))
            .unwrap_or_default(),
        Kind::Bool => if doc.and_then(|d| schema::get_bool(d, r.path)).unwrap_or(false) {
            "On"
        } else {
            "Off"
        }
        .to_string(),
        Kind::U32 { .. } => doc
            .and_then(|d| schema::get_f64(d, r.path))
            .map(|v| format!("{}{}", v as u32, r.unit))
            .unwrap_or_default(),
        Kind::F32 { .. } | Kind::AutoF32 { .. } => doc
            .and_then(|d| schema::get_f64(d, r.path))
            .map(|v| format!("{v:.2}{}", r.unit))
            .unwrap_or_default(),
    }
}

pub fn reset_row(page: Page) -> Element<'static, Message> {
    row::with_capacity(1)
        .push(button::standard("Reset this page").on_press(Message::ResetPage(page)))
        .into()
}

pub fn apply_row<'a>(
    dirty: bool,
    apply: Message,
    revert: Message,
    note: &'a str,
) -> Element<'a, Message> {
    let spacing = cosmic::theme::spacing();
    let mut r = row::with_capacity(4)
        .spacing(spacing.space_xs)
        .align_y(Alignment::Center)
        .push(button::suggested("Apply").on_press_maybe(dirty.then_some(apply)))
        .push(button::standard("Revert").on_press_maybe(dirty.then_some(revert)));
    if !note.is_empty() {
        r = r.push(text::caption(note));
    }
    r.into()
}
