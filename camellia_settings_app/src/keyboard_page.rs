// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Settings > Keyboard: modifier key, keyboard layouts, and shortcuts grouped
//! by mode (Tiling mode, Floating mode, Window management, Workspaces, System
//! & launcher).

use cosmic::Element;
use cosmic::iced::Alignment;
use cosmic::widget::{button, column, dropdown, row, settings, text};

use crate::keybindings::{self, Modifier};
use crate::page_common::{apply_row, reset_row, row_item};
use crate::schema::{self, Page};
use crate::{App, Message};

/// Events emitted by the Keyboard page (layouts and shortcuts).
#[derive(Clone, Debug)]
pub enum KeyboardMsg {
    LayoutMove(usize, bool),
    LayoutRemove(usize),
    LayoutAdd(usize),
    Mod(usize, Modifier, bool),
    Key(usize, usize),
    Bind(keybindings::Slot),
    Apply,
    Revert,
}

pub fn view(app: &App) -> Element<'_, Message> {
    let spacing = cosmic::theme::spacing();
    let mut col = settings::view_column(Vec::new());
    let duplicates = app.bindings.duplicates();
    let slots = keybindings::slots();

    // Modifier key.
    let mut modifier = settings::section().title("Modifier");
    for r in schema::rows_for(Page::Keyboard) {
        modifier = modifier.add(row_item(app, r));
    }
    col = col.push(modifier);

    // Keyboard layouts.
    col = col.push(layouts_section(app));

    // Mode-grouped shortcuts.
    for group in keybindings::Group::ALL {
        let mut g = settings::section().title(group.title());
        g = g.add(text::caption(group.description()));
        for slot in slots.iter().filter(|s| s.group() == group) {
            let heading = text::heading(slot.title());
            let mut item = column::with_capacity(3).spacing(spacing.space_xxs).push(heading);
            match app.bindings.row_for(slot) {
                Some(i) => {
                    let b = &app.bindings.rows[i];
                    let mut mods = row::with_capacity(4).spacing(spacing.space_xxs);
                    for m in Modifier::ALL {
                        let on = b.has(m);
                        let btn = button::text(m.label())
                            .on_press(Message::Keyboard(KeyboardMsg::Mod(i, m, !on)));
                        mods = mods.push(if on {
                            btn.class(cosmic::theme::Button::Suggested)
                        } else {
                            btn
                        });
                    }
                    let key_control: Element<'_, Message> = if slot.is_workspace() {
                        text::body("+ 1–9").into()
                    } else {
                        dropdown(keybindings::KEYS, Some(b.key), move |k| {
                            Message::Keyboard(KeyboardMsg::Key(i, k))
                        })
                        .into()
                    };
                    item = item.push(
                        row::with_capacity(2)
                            .spacing(spacing.space_xs)
                            .align_y(Alignment::Center)
                            .push(mods)
                            .push(key_control),
                    );
                    if duplicates.contains(&i) {
                        item = item.push(text::caption(format!(
                            "{} conflicts with another shortcut in this mode.",
                            b.chord()
                        )));
                    }
                }
                None => {
                    let slot = slot.clone();
                    item = item.push(
                        row::with_capacity(2)
                            .spacing(spacing.space_xs)
                            .align_y(Alignment::Center)
                            .push(text::caption("Not set"))
                            .push(
                                button::standard("Set shortcut")
                                    .on_press(Message::Keyboard(KeyboardMsg::Bind(slot))),
                            ),
                    );
                }
            }
            g = g.add(item);
        }
        col = col.push(g);
    }

    // Apply / Revert bar.
    let mut section = settings::section().title("Shortcut changes");
    if !app.bindings.opaque.is_empty() {
        section = section.add(text::caption(format!(
            "{} custom shortcut(s) use keys not listed above and will be preserved.",
            app.bindings.opaque.len()
        )));
    }
    section = section.add(apply_row(
        app.bindings_dirty,
        Message::Keyboard(KeyboardMsg::Apply),
        Message::Keyboard(KeyboardMsg::Revert),
        "Pick modifiers and a key for each action, then click Apply.",
    ));
    col = col.push(section);
    col = col.push(reset_row(Page::Keyboard));
    col.into()
}

fn layouts_section(app: &App) -> Element<'_, Message> {
    let spacing = cosmic::theme::spacing();
    let installed = app.installed_layouts();
    let mut s = settings::section().title("Keyboard layouts");
    let n = installed.len();
    for (i, name) in installed.iter().enumerate() {
        let (label, title) = crate::layout_names::LAYOUTS
            .iter()
            .find(|(nm, _, _)| nm == name)
            .map(|(_, l, t)| (*l, *t))
            .unwrap_or(("??", "Unknown layout"));
        let controls = row::with_capacity(3)
            .spacing(spacing.space_xxs)
            .align_y(Alignment::Center)
            .push(
                button::icon(cosmic::widget::icon::from_name("go-up-symbolic").size(16))
                    .on_press_maybe(
                        (i > 0).then_some(Message::Keyboard(KeyboardMsg::LayoutMove(i, true))),
                    ),
            )
            .push(
                button::icon(cosmic::widget::icon::from_name("go-down-symbolic").size(16))
                    .on_press_maybe(
                        (i + 1 < n).then_some(Message::Keyboard(KeyboardMsg::LayoutMove(i, false))),
                    ),
            )
            .push(
                button::icon(cosmic::widget::icon::from_name("edit-delete-symbolic").size(16))
                    .on_press_maybe(
                        (n > 1).then_some(Message::Keyboard(KeyboardMsg::LayoutRemove(i))),
                    ),
            );
        let heading = if i == 0 {
            format!("{title} ({label} · default)")
        } else {
            format!("{title} ({label})")
        };
        s = s.add(settings::item(heading, controls));
    }
    let available = app.available_layouts();
    let titles: Vec<String> = available.iter().map(|(_, l, t)| format!("{t} ({l})")).collect();
    s = s.add(
        settings::item::builder("Add layout")
            .description("Press Mod+Shift+Space to switch between installed layouts.")
            .control(dropdown(titles, None, |j| Message::Keyboard(KeyboardMsg::LayoutAdd(j)))),
    );
    s.into()
}
