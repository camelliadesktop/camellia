// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! The three pages (§5.2). Views only: every number arrives in
//! [`crate::MonitorApp`] from the sampler.

use crate::graph::{Hue, graph, meter};
use crate::rows::{AppRow, ComponentRow, Group, SortBy, short_name, visible};
use crate::sampler::{Pressure, Source};
use camellia_l10n::format;

use crate::{Message, MonitorApp};
use camellia_l10n::fl;
use camellia_monitor::graphics::Renderer;
use cosmic::Element;
use cosmic::iced::{Alignment, Length};
use cosmic::widget::{
    button, column, container, icon, row, scrollable, search_input, settings, space, text,
};

/// Column widths of the tables, in logical pixels.
const CPU_W: f32 = 56.0;
const MEMORY_W: f32 = 80.0;
const GRAPHICS_W: f32 = 112.0;
const FRAMES_W: f32 = 80.0;
const ICON: u16 = 24;

fn page<'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    let spacing = cosmic::theme::spacing();
    scrollable(container(content).padding([spacing.space_s, spacing.space_l]).width(Length::Fill))
        .height(Length::Fill)
        .into()
}

/// One line naming what this page cannot show, and why.
fn gaps<'a>(app: &MonitorApp, sources: &[Source]) -> Option<Element<'a, Message>> {
    let missing: Vec<String> =
        sources.iter().filter(|s| app.is_unavailable(**s)).map(|s| s.label()).collect();
    if missing.is_empty() {
        return None;
    }
    Some(text::caption(fl!("not-available", what = missing.join(", "))).into())
}

fn cell<'a>(s: String, width: f32) -> Element<'a, Message> {
    container(text::body(s)).width(Length::Fixed(width)).align_x(Alignment::End).into()
}

fn header_cell<'a>(s: String, width: f32) -> Element<'a, Message> {
    container(text::caption_heading(s)).width(Length::Fixed(width)).align_x(Alignment::End).into()
}

fn cpu_text(cpu: Option<f32>) -> String {
    cpu.map(format::percent).unwrap_or_else(|| "\u{2013}".into())
}

/// A small square of `hue`, for a legend.
fn swatch<'a>(hue: Hue) -> Element<'a, Message> {
    container(space::horizontal())
        .width(Length::Fixed(10.0))
        .height(Length::Fixed(10.0))
        .class(cosmic::style::Container::custom(move |theme| {
            cosmic::iced::widget::container::Style {
                background: Some(cosmic::iced::Background::Color(hue.color(theme))),
                border: cosmic::iced::Border { radius: 2.0.into(), ..Default::default() },
                ..Default::default()
            }
        }))
        .into()
}

fn legend<'a>(parts: &[(String, u64, Hue)]) -> Element<'a, Message> {
    let spacing = cosmic::theme::spacing();
    let mut col = column::with_capacity(parts.len()).spacing(spacing.space_xxxs);
    for (label, bytes, hue) in parts {
        col = col.push(
            row::with_capacity(3)
                .spacing(spacing.space_xxs)
                .align_y(Alignment::Center)
                .push(swatch(*hue))
                .push(text::body(label.clone()).width(Length::Fill))
                .push(text::body(format::bytes(*bytes))),
        );
    }
    col.into()
}

// -- Apps ---------------------------------------------------------------

fn app_row<'a>(app: &'a MonitorApp, r: &'a AppRow) -> Element<'a, Message> {
    let spacing = cosmic::theme::spacing();
    let entry = app.library.by_id(&r.app_id);
    let name = entry.map(|e| e.name.clone()).unwrap_or_else(|| r.app_id.clone());
    let glyph = match entry.and_then(|e| e.icon_file_path()) {
        Some(path) => icon::from_path(path).icon().size(ICON),
        None => icon::from_name(entry.map_or("application-x-executable", |e| e.icon_name()))
            .size(ICON)
            .icon(),
    };
    let graphics = match (r.graphics_bytes, r.graphics) {
        (Some(bytes), Some(g)) => format!(
            "{} \u{b7} {}",
            format::bytes(bytes),
            if g.renderer == Renderer::Gpu { "GPU" } else { "CPU" }
        ),
        (Some(bytes), None) => format::bytes(bytes),
        // sysmem not read (or not routed): the renderer is still known.
        (None, Some(g)) => {
            format!("\u{2013} \u{b7} {}", if g.renderer == Renderer::Gpu { "GPU" } else { "CPU" })
        }
        (None, None) => "\u{2013}".into(),
    };
    let fps = r.fps.map(|f| format::per_second(f as f64)).unwrap_or_else(|| "\u{2013}".into());
    let selected = app.selected_app.as_deref() == Some(r.app_id.as_str());
    let content = row::with_capacity(6)
        .spacing(spacing.space_s)
        .align_y(Alignment::Center)
        .push(glyph)
        .push(text::body(name).width(Length::Fill))
        .push(cell(cpu_text(r.cpu), CPU_W))
        .push(cell(format::bytes(r.memory), MEMORY_W))
        .push(cell(graphics, GRAPHICS_W))
        .push(cell(fps, FRAMES_W));
    button::custom(content)
        .class(cosmic::theme::Button::ListItem([8.0; 4]))
        .selected(selected)
        .padding([spacing.space_xxs, spacing.space_xs])
        .width(Length::Fill)
        .on_press(Message::SelectApp(r.app_id.clone()))
        .into()
}

pub fn apps(app: &MonitorApp) -> Element<'_, Message> {
    let spacing = cosmic::theme::spacing();
    let can_act = app.selected_app.is_some() && app.busy.is_none();
    let actions = row::with_capacity(4)
        .spacing(spacing.space_xs)
        .align_y(Alignment::Center)
        .push(text::title3(fl!("apps")))
        .push(space::horizontal())
        .push(button::standard(fl!("quit")).on_press_maybe(can_act.then_some(Message::Quit)))
        .push(
            button::destructive(fl!("force-quit-ask"))
                .on_press_maybe(can_act.then_some(Message::AskForceQuit)),
        );
    let header = row::with_capacity(6)
        .spacing(spacing.space_s)
        .padding([0, spacing.space_xs])
        .push(space::horizontal().width(Length::Fixed(ICON as f32)))
        .push(text::caption_heading(fl!("name")).width(Length::Fill))
        .push(header_cell(fl!("cpu"), CPU_W))
        .push(header_cell(fl!("memory"), MEMORY_W))
        .push(header_cell(fl!("graphics"), GRAPHICS_W))
        .push(header_cell(fl!("presents"), FRAMES_W));
    let mut col = column::with_capacity(8).spacing(spacing.space_xs).push(actions);
    if let Some(g) = gaps(app, &[Source::Attribution, Source::Tasks, Source::Inspect]) {
        col = col.push(g);
    }
    col = col.push(header);
    match &app.components {
        None if app.is_unavailable(Source::Attribution) => {}
        None => col = col.push(text::body(fl!("reading"))),
        Some(c) if c.apps.is_empty() => col = col.push(text::body(fl!("no-apps"))),
        Some(c) => {
            let mut list = column::with_capacity(c.apps.len()).spacing(spacing.space_xxxs);
            for r in &c.apps {
                list = list.push(app_row(app, r));
            }
            col = col.push(list);
        }
    }
    col = col.push(text::caption(fl!("apps-note")));
    page(col)
}

// -- Processes ----------------------------------------------------------

fn component_row<'a>(app: &'a MonitorApp, r: &'a ComponentRow) -> Element<'a, Message> {
    let spacing = cosmic::theme::spacing();
    let expanded = app.expanded.contains(&r.id);
    let chevron = if r.processes.is_empty() {
        Element::from(space::horizontal().width(Length::Fixed(16.0)))
    } else {
        icon::from_name(if expanded { "pan-down-symbolic" } else { "pan-end-symbolic" })
            .size(16)
            .icon()
            .into()
    };
    let head = row::with_capacity(4)
        .spacing(spacing.space_s)
        .align_y(Alignment::Center)
        .push(chevron)
        .push(text::body(short_name(&r.name).to_string()).width(Length::Fill))
        .push(cell(cpu_text(r.cpu), CPU_W))
        .push(cell(format::bytes(r.memory), MEMORY_W));
    let head = button::custom(head)
        .class(cosmic::theme::Button::ListItem([8.0; 4]))
        .padding([spacing.space_xxxs, spacing.space_xs])
        .width(Length::Fill)
        .on_press(Message::Toggle(r.id));
    if !expanded {
        return head.into();
    }
    let mut col = column::with_capacity(r.processes.len() + 2).push(head);
    let mut detail = row::with_capacity(2)
        .spacing(spacing.space_s)
        .padding([0, spacing.space_xs, 0, spacing.space_l])
        .align_y(Alignment::Center)
        .push(text::caption(r.name.clone()).width(Length::Fill));
    if let Some(app_id) = r.class.app_id() {
        detail = detail.push(
            button::text(fl!("quit-app"))
                .on_press_maybe(app.busy.is_none().then(|| Message::QuitApp(app_id.to_string()))),
        );
    }
    col = col.push(detail);
    for p in &r.processes {
        col = col.push(
            row::with_capacity(4)
                .spacing(spacing.space_s)
                .padding([0, spacing.space_xs, 0, spacing.space_l])
                .push(text::body(p.name.clone()).width(Length::Fill))
                .push(text::caption(format!("{}", p.koid)))
                .push(cell(cpu_text(p.cpu), CPU_W))
                .push(space::horizontal().width(Length::Fixed(MEMORY_W))),
        );
    }
    col.into()
}

pub fn processes(app: &MonitorApp) -> Element<'_, Message> {
    let spacing = cosmic::theme::spacing();
    let sort = |label, by: SortBy| {
        if app.sort == by { button::suggested(label) } else { button::text(label) }
            .on_press(Message::Sort(by))
    };
    let tools = row::with_capacity(4)
        .spacing(spacing.space_xs)
        .align_y(Alignment::Center)
        .push(search_input(fl!("search"), &app.query).on_input(Message::Query).width(Length::Fill))
        .push(text::caption(fl!("sort-by")))
        .push(sort(fl!("memory"), SortBy::Memory))
        .push(sort(fl!("cpu"), SortBy::Cpu));
    let mut col = column::with_capacity(8)
        .spacing(spacing.space_xs)
        .push(text::title3(fl!("processes")))
        .push(tools);
    if let Some(g) = gaps(app, &[Source::Attribution, Source::Tasks]) {
        col = col.push(g);
    }
    let Some(c) = &app.components else {
        if !app.is_unavailable(Source::Attribution) {
            col = col.push(text::body(fl!("reading")));
        }
        return page(col);
    };
    for group in Group::ALL {
        let rows = visible(&c.components, group, &app.query, app.sort);
        let mut section = column::with_capacity(rows.len() + 2).spacing(spacing.space_xxxs).push(
            row::with_capacity(3)
                .spacing(spacing.space_s)
                .padding([spacing.space_xs, spacing.space_xs, 0, spacing.space_xs])
                .push(
                    text::heading(format!("{} ({})", group.title(), rows.len()))
                        .width(Length::Fill),
                )
                .push(header_cell(fl!("cpu"), CPU_W))
                .push(header_cell(fl!("memory"), MEMORY_W)),
        );
        for i in rows {
            section = section.push(component_row(app, &c.components[i]));
        }
        col = col.push(section);
    }
    col = col.push(text::caption(fl!("processes-note")));
    page(col)
}

// -- Resources ----------------------------------------------------------

fn card<'a>(title: String, figure: String, body: Element<'a, Message>) -> Element<'a, Message> {
    let spacing = cosmic::theme::spacing();
    settings::section()
        .title(title)
        .add(
            column::with_capacity(2)
                .spacing(spacing.space_xs)
                .push(text::title4(figure))
                .push(body),
        )
        .into()
}

fn pressure_text(p: Option<Pressure>) -> (String, Hue) {
    match p {
        // Not known yet, or the provider went: never shown as Normal.
        None => ("\u{2013}".into(), Hue::Muted),
        Some(p @ Pressure::Normal) => (p.describe(), Hue::Green),
        Some(p @ Pressure::Warning) => (p.describe(), Hue::Warning),
        Some(p @ Pressure::Critical) => (p.describe(), Hue::Destructive),
    }
}

pub fn resources(app: &MonitorApp) -> Element<'_, Message> {
    let spacing = cosmic::theme::spacing();
    let r = &app.resources;
    let mut col =
        column::with_capacity(6).spacing(spacing.space_m).push(text::title3(fl!("resources")));
    if let Some(g) = gaps(app, &[Source::Kernel, Source::Inspect, Source::Pressure]) {
        col = col.push(g);
    }

    // CPU: the machine's graph, then each core.
    let mut cpu = column::with_capacity(3).spacing(spacing.space_xs).push(graph(
        &r.cpu_history,
        1.0,
        Hue::Accent,
    ));
    if let Some(usage) = &r.cpu {
        let mut cores = column::with_capacity(usage.per_core.len()).spacing(spacing.space_xxxs);
        for (i, busy) in (1u32..).zip(&usage.per_core) {
            cores = cores.push(
                row::with_capacity(3)
                    .spacing(spacing.space_s)
                    .align_y(Alignment::Center)
                    .push(text::body(fl!("core", number = i)).width(Length::Fixed(80.0)))
                    .push(meter(vec![((busy * 1000.0) as u64, Hue::Accent)], 1000))
                    .push(cell(format::percent(*busy), CPU_W)),
            );
        }
        cpu = cpu.push(cores);
    }
    let cpu_figure = r.cpu.as_ref().map_or_else(|| "\u{2013}".into(), |u| format::percent(u.total));
    col = col.push(card(fl!("cpu"), cpu_figure, cpu.into()));

    // Memory: used over time, what it is used for, the pressure level.
    let mut memory = column::with_capacity(4).spacing(spacing.space_xs).push(graph(
        &r.memory_history,
        1.0,
        Hue::Accent,
    ));
    let memory_figure = match &r.memory {
        Some(m) => {
            let parts = [
                (fl!("apps-services"), m.vmo.saturating_sub(m.reclaimable), Hue::Purple),
                (fl!("caches"), m.reclaimable, Hue::Yellow),
                (fl!("kernel"), m.kernel, Hue::Orange),
                (fl!("compressed"), m.compressed, Hue::Green),
                (fl!("other"), m.other, Hue::Muted),
            ];
            memory = memory
                .push(meter(parts.iter().map(|(_, b, h)| (*b, *h)).collect(), m.total))
                .push(legend(&parts));
            fl!(
                "memory-used",
                used = format::bytes(m.used),
                total = format::bytes(m.total),
                percent = format::percent(m.used_fraction())
            )
        }
        None => "\u{2013}".into(),
    };
    if !app.is_unavailable(Source::Pressure) {
        let (label, hue) = pressure_text(r.pressure);
        memory = memory.push(
            row::with_capacity(3)
                .spacing(spacing.space_xxs)
                .align_y(Alignment::Center)
                .push(swatch(hue))
                .push(text::body(fl!("memory-pressure")))
                .push(text::body(label)),
        );
    }
    col = col.push(card(fl!("memory"), memory_figure, memory.into()));

    // Disk: free of total, what holds it, activity.
    let mut disk = column::with_capacity(5).spacing(spacing.space_xs);
    let disk_figure = match &r.disk {
        Some(d) => {
            // "You" only once the account's volume is found, and "Other
            // accounts" only when there are any: a zero that means "not
            // known" never reads as one that means "empty".
            let mut parts = vec![
                (fl!("apps-system"), d.apps_and_system, Hue::Accent),
                (fl!("system-data"), d.system_data, Hue::Orange),
            ];
            if let Some(you) = d.you {
                parts.push((fl!("you"), you, Hue::Yellow));
            }
            if d.other_account_count > 0 {
                parts.push((fl!("other-accounts"), d.other_accounts, Hue::Purple));
            }
            parts.push((fl!("other"), d.other, Hue::Muted));
            disk = disk
                .push(meter(parts.iter().map(|(_, b, h)| (*b, *h)).collect(), d.total))
                .push(legend(&parts));
            fl!("disk-free", free = format::bytes(d.free), total = format::bytes(d.total))
        }
        None => "\u{2013}".into(),
    };
    let activity = match (r.disk_reads, r.disk_writes) {
        (None, None) => fl!("activity-unknown"),
        (reads, writes) => fl!(
            "activity",
            reads = format::per_second(reads.unwrap_or(0.0)),
            writes = format::per_second(writes.unwrap_or(0.0))
        ),
    };
    disk = disk
        .push(text::body(activity))
        .push(
            graph(&r.disk_history, r.disk_history.max().unwrap_or(0.0).max(1.0), Hue::Accent)
                .height(40.0),
        )
        .push(text::caption(fl!("app-sizes")));
    col = col.push(card(fl!("disk"), disk_figure, disk.into()));

    // Network: each interface's traffic, and the total over time.
    let mut net = column::with_capacity(r.network.len() + 1).spacing(spacing.space_xxxs);
    for n in &r.network {
        let rate = |v: Option<f64>| v.map(format::byte_rate).unwrap_or_else(|| "\u{2013}".into());
        net = net.push(
            row::with_capacity(3)
                .spacing(spacing.space_s)
                .push(text::body(n.name.clone()).width(Length::Fill))
                .push(text::body(format!("\u{2193} {}", rate(n.rx_per_s))))
                .push(text::body(format!("\u{2191} {}", rate(n.tx_per_s)))),
        );
    }
    let net_figure = match r.network_history.last() {
        Some(total) => format::byte_rate(total as f64),
        // No rate yet: a dash, as each interface's row shows.
        None => "\u{2013}".into(),
    };
    let net = column::with_capacity(2)
        .spacing(spacing.space_xs)
        .push(
            graph(
                &r.network_history,
                r.network_history.max().unwrap_or(0.0).max(1024.0),
                Hue::Green,
            )
            .height(40.0),
        )
        .push(net);
    col = col.push(card(fl!("network"), net_figure, net.into()));
    page(col)
}
