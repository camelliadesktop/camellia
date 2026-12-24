// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! `camellia_panel` (ROADMAP E2) -- Camellia's top bar, and the first real
//! shell client.
//!
//! It is an ordinary libcosmic application. E1's design claimed a shell
//! surface needs no new client contract and this is the proof: the only thing
//! that makes this a panel rather than a window is the `[[shell_surface]]`
//! block in `camellia.toml` that launches it. `winit_fuchsia_runtime::
//! bootstrap()` serves `fuchsia.ui.app.ViewProvider` and waits for
//! `CreateView2` exactly as it does for an application, and the window manager
//! cannot tell the difference.
//!
//! Three things about it are deliberate:
//!
//! * **The background is not drawn here.** The window manager paints a
//!   Flatland filled rect behind the viewport, coloured from
//!   `[[shell_surface]] background`. That is what makes the colour
//!   configurable at all -- this component cannot read the window manager's
//!   `camellia.toml` -- and a filled rect costs no buffer and no raster. The
//!   panel therefore draws on a **transparent** ground.
//! * **The layout is four slots**, each a function returning an `Element`, so
//!   A8 phase 4 can replace any one of them with an applet viewport without
//!   the panel changing shape.
//! * **The clock is in-process, not an applet** (F2 is the applet). It is the
//!   first use of `iced::time::every` anywhere in Camellia, and therefore the
//!   first real exercise of the tokio time driver A8 phase 0 enabled.

camellia_l10n::catalogue!();

mod applets;
mod layouts;
mod menu;
mod power_button;
mod settings;
mod workspaces;

use camellia_l10n::fl;
use cosmic::app::{Core, Settings, Task};
use cosmic::iced::core::{Rectangle, id};
use cosmic::iced::{Alignment, Length, Subscription, window};
use cosmic::widget::{button, container, divider, icon, mouse_area, row, text};
use cosmic::{Application, Element};
use fuchsia_inspect::{NumericProperty, Property};

/// Panel height in device pixels is the window manager's business; this is the
/// inner padding that keeps the row off the edges.
const EDGE_PADDING: u16 = 8;
/// The gap between items in the right group and between applets, logical
/// pixels: with content-sized slots (`applets::CATALOGUE`) about 16 px
/// between icons, as macOS spaces its menu-bar items.
const APPLET_SPACING: u16 = 4;

/// SEC3 §7: the overflow popup's inner padding, logical pixels.
const OVERFLOW_PADDING: u16 = 6;

/// SEC3 §7: `<<`. The icon set has no double chevron, so it is two of
/// cosmic-icons' `go-previous-symbolic` chevrons, overlapped (symbolic: the
/// theme colours it).
const OVERFLOW_SVG: &[u8] = br##"<svg width="16" height="16" viewBox="0 0 16 16" xmlns="http://www.w3.org/2000/svg">
<g transform="translate(-2.5 2) scale(0.75)"><path d="M4.2 8.61C4.2 8.61 4 8.37 4 8.01C4 7.65 4.2 7.41 4.2 7.41L10.4 1.22C10.4 1.22 11.14 0.64 11.75 1.37C12.28 1.96 11.8 2.62 11.8 2.62L6.5 8.01L11.8 13.41C11.8 13.41 12.28 14.01 11.75 14.66C11.16 15.33 10.4 14.81 10.4 14.81L4.2 8.61Z" fill="#232323"/></g>
<g transform="translate(2.5 2) scale(0.75)"><path d="M4.2 8.61C4.2 8.61 4 8.37 4 8.01C4 7.65 4.2 7.41 4.2 7.41L10.4 1.22C10.4 1.22 11.14 0.64 11.75 1.37C12.28 1.96 11.8 2.62 11.8 2.62L6.5 8.01L11.8 13.41C11.8 13.41 12.28 14.01 11.75 14.66C11.16 15.33 10.4 14.81 10.4 14.81L4.2 8.61Z" fill="#232323"/></g>
</svg>"##;

fn overflow_icon() -> cosmic::widget::icon::Handle {
    let mut handle = cosmic::widget::icon::from_svg_bytes(OVERFLOW_SVG);
    handle.symbolic = true;
    handle
}

fn overflow_button_id() -> id::Id {
    id::Id::new("camellia-panel-overflow")
}

/// The system menu's popup, in design units. Sized by the operator; libcosmic's
/// own applet menus are 360 wide (`applet::popup_container`), so the width is
/// at least not foreign.
const MENU_WIDTH: u32 = 360;
/// A12b: the keyboard-layout list's: its widest name in any language.
const LAYOUTS_WIDTH: u32 = 260;
/// A page taller than this scrolls (logical px).
const MENU_MAX_HEIGHT: f32 = 720.0;

fn menu_autosize_id() -> id::Id {
    id::Id::new("camellia-panel-menu-autosize")
}

fn layouts_button_id() -> id::Id {
    id::Id::new("camellia-panel-layouts")
}

fn layouts_autosize_id() -> id::Id {
    id::Id::new("camellia-panel-layouts-autosize")
}

/// F0: an applet that fails this many times in a row without a healthy run
/// is given up until the layout names it again.
const APPLET_GIVE_UP_AFTER: u32 = 5;

/// F0: the applets in Inspect (`root/applets`): the layout, and for every
/// applet the panel can host whether it is shown, whether its view is up,
/// how many times it was embedded, its consecutive failures and whether it
/// was given up. What the scenarios wait on, and the first thing to read
/// when an applet is missing.
struct AppletsInspect {
    layout: fuchsia_inspect::StringProperty,
    /// SEC3 §7: how many installed applets overflow.
    overflow: fuchsia_inspect::UintProperty,
    applets: std::collections::HashMap<&'static str, AppletInspect>,
    _node: fuchsia_inspect::Node,
}

struct AppletInspect {
    shown: fuchsia_inspect::UintProperty,
    ready: fuchsia_inspect::UintProperty,
    embeddings_total: fuchsia_inspect::UintProperty,
    failures: fuchsia_inspect::UintProperty,
    gave_up: fuchsia_inspect::UintProperty,
    /// F8: why the app host refused it (empty: not refused).
    refused: fuchsia_inspect::StringProperty,
    /// F8: how often it did not present in time.
    timed_out_total: fuchsia_inspect::UintProperty,
    /// SEC3 §7: it does not fit in the bar (behind `<<`).
    overflowed: fuchsia_inspect::UintProperty,
    _node: fuchsia_inspect::Node,
}

impl AppletInspect {
    fn new(parent: &fuchsia_inspect::Node, name: &str) -> AppletInspect {
        let n = parent.create_child(name);
        AppletInspect {
            shown: n.create_uint("shown", 0),
            ready: n.create_uint("ready", 0),
            embeddings_total: n.create_uint("embeddings_total", 0),
            failures: n.create_uint("failures", 0),
            gave_up: n.create_uint("gave_up", 0),
            refused: n.create_string("refused", ""),
            timed_out_total: n.create_uint("timed_out_total", 0),
            overflowed: n.create_uint("overflowed", 0),
            _node: n,
        }
    }
}

impl AppletsInspect {
    fn new() -> AppletsInspect {
        let node = fuchsia_inspect::component::inspector().root().create_child("applets");
        let applets = applets::CATALOGUE
            .iter()
            .map(|a| (a.name, AppletInspect::new(&node, a.name)))
            .collect();
        AppletsInspect {
            layout: node.create_string("layout", ""),
            overflow: node.create_uint("overflow", 0),
            applets,
            _node: node,
        }
    }

    fn applet(&self, name: &str) -> Option<&AppletInspect> {
        self.applets.get(name)
    }

    /// F8: an installed applet's node, made when it first appears.
    fn ensure(&mut self, name: &'static str) {
        if !self.applets.contains_key(name) {
            let entry = AppletInspect::new(&self._node, name);
            self.applets.insert(name, entry);
        }
    }
}

/// F0: one shown applet's slot -- whether its view is up, and when to
/// relaunch it.
struct Slot {
    /// Its view is up and placed: the slot is a hole it fills.
    ready: bool,
    /// When this embedding was asked for, for the relaunch policy's uptime.
    started: std::time::Instant,
    /// Bumped by every embedding; a relaunch timer that fires for an older
    /// one (since relaunched, hidden, or shown again) is ignored.
    generation: u64,
    policy: camellia_relaunch::RelaunchPolicy,
    /// F8: the app host refused it: no hole, no relaunch, until the
    /// applets change (`apply_layout`).
    refused: bool,
}

impl Slot {
    fn new() -> Slot {
        Slot {
            refused: false,
            ready: false,
            started: std::time::Instant::now(),
            generation: 0,
            policy: camellia_relaunch::RelaunchPolicy::default()
                .giving_up_after(APPLET_GIVE_UP_AFTER),
        }
    }
}

/// The identified container wrapping the applet slot, so its bounds can be
/// measured. Same mechanism as the system menu's anchor, and cached for the
/// same reason (A8 §17.9's `visible_bounds` traversal hazard).
fn applet_slot_id(name: &str) -> id::Id {
    id::Id::new(format!("camellia-panel-applet-slot-{name}"))
}

/// The bar's height before the window manager has said otherwise -- the
/// packaged `shell_surface.size`. The live value is `Panel::height`.
const PANEL_HEIGHT: f32 = 36.0;

/// The identified container wrapping the system-menu button, so its bounds can
/// be measured. A `Positioner`'s `anchor_rect` is in the parent surface's own
/// coordinates, so a hard-coded rectangle would place the menu somewhere
/// rather than under its button.
fn menu_anchor_id() -> id::Id {
    id::Id::new("camellia-panel-system-menu")
}

pub struct Panel {
    core: Core,
    /// From E0's `WatchWorkspaces`. `None` until the first reply arrives, so
    /// the indicator can be absent rather than wrong.
    workspaces: Option<Workspaces>,
    /// A12: the keyboard layouts, from `WatchLayout`. `None` until the first
    /// reply, as above.
    layouts: Option<layouts::Layouts>,
    /// A12b: the layout list's popup, while open.
    layouts_window: Option<window::Id>,
    /// The system menu's popup window, while one is open.
    menu_window: Option<window::Id>,
    /// F6: every window (`WatchWindows`), for which workspaces hold a
    /// visible one.
    windows: Vec<winit_fuchsia_runtime::shell::WindowSummary>,
    /// F6: the rectangle the pointer is over, and the hover's generation (a
    /// label timer for an earlier hover is ignored).
    ws_hover: Option<(u32, u64)>,
    ws_hover_generation: u64,
    /// F6: the hover label popup, and whose it is.
    ws_label: Option<(window::Id, u32)>,
    /// F6: the indicator's bounds, measured when the workspaces or the bar
    /// change, for the hover.
    ws_bounds: Option<Rectangle>,
    /// F6: where the pointer last moved on the bar (for the wheel).
    ws_pointer: Option<cosmic::iced::Point>,
    ws_inspect: WorkspacesInspect,
    /// Which page of the menu is showing. Reset each time it opens.
    menu_page: menu::Page,
    /// F0: what the bar shows (`panel.applets`), and the slot of each applet
    /// in it. Empty until the configuration has answered.
    applet_layout: applets::Layout,
    /// F8: the installed apps' applets (the Library's), for their widths.
    installed: Vec<applets::Installed>,
    slots: std::collections::HashMap<&'static str, Slot>,
    applets_inspect: AppletsInspect,
    /// The system-menu button's measured bounds, kept after the first
    /// successful measurement.
    ///
    /// Re-measuring on every open was wrong in a way that only showed on the
    /// *second* open: `container::visible_bounds` runs its operation across
    /// **every** live window, and the fork's `container` pops its scrollable
    /// stack before descending rather than after (recorded as the residual in
    /// A8 §17.9). With the popup's own scrollable in the tree, the answer came
    /// back intersected against the wrong viewport and the menu opened a menu's
    /// height too low.
    ///
    /// Caching is also just correct: the button is at a fixed place in a bar
    /// whose height does not change, so measuring it once is measuring it.
    menu_anchor: Option<Rectangle>,
    /// The bar's own height in logical units -- the window manager's number
    /// (config `size`, scaled), tracked from resizes. Every menu under the
    /// bar hangs from this edge.
    height: f32,
    /// SEC3 §7: the bar's width, logical, from the same resizes: installed
    /// applets share a third of it.
    width: f32,
    /// SEC3 §7: the layout as configured; `applet_layout` is what the bar
    /// shows of it, without `overflow`.
    full_layout: applets::Layout,
    /// SEC3 §7: installed applets that do not fit, behind the `<<` button.
    overflow: Vec<&'static str>,
    /// SEC3 §7: the overflow popup, while open, and its view's koid once
    /// known (its applets are embedded in it).
    overflow_window: Option<window::Id>,
    overflow_koid: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Workspaces {
    pub count: u32,
    pub active: u32,
}

/// F6: a workspace rectangle's size, the gap between them, and the hover
/// label's delay and height.
const WS_RECT: (f32, f32) = (22.0, 18.0);
const WS_GAP: u16 = 4;
const WS_LABEL_DELAY: std::time::Duration = std::time::Duration::from_millis(600);
const WS_LABEL_H: u32 = 30;

fn ws_row_id() -> id::Id {
    id::Id::new("camellia-panel-workspaces")
}

fn ws_rect_id(index: u32) -> id::Id {
    id::Id::new(format!("camellia-panel-workspace-{index}"))
}

/// F6: a rectangle's look: the accent filled (current), tinted (occupied),
/// or nothing with a slightly dimmed number (empty).
fn ws_style(look: workspaces::Look) -> cosmic::style::Container<'static> {
    cosmic::style::Container::custom(move |theme| {
        let cosmic = theme.cosmic();
        let on = cosmic::iced::Color::from(cosmic.background(theme.transparent).on);
        let accent = cosmic::iced::Color::from(cosmic.accent_color());
        let (background, text) = match look {
            workspaces::Look::Current => {
                (Some(accent), cosmic::iced::Color::from(cosmic.accent.on))
            }
            workspaces::Look::Occupied => (Some(cosmic::iced::Color { a: 0.30, ..accent }), on),
            workspaces::Look::Empty => (None, cosmic::iced::Color { a: 0.75, ..on }),
        };
        cosmic::iced::widget::container::Style {
            text_color: Some(text),
            background: background.map(cosmic::iced::Background::Color),
            border: cosmic::iced::Border { radius: 4.0.into(), ..Default::default() },
            ..Default::default()
        }
    })
}

/// F6: `root/workspaces`.
struct WorkspacesInspect {
    active: fuchsia_inspect::UintProperty,
    /// Each workspace's look, in order: `"current,occupied,empty,empty"`.
    states: fuchsia_inspect::StringProperty,
    _node: fuchsia_inspect::Node,
}

impl WorkspacesInspect {
    fn new() -> WorkspacesInspect {
        let node = fuchsia_inspect::component::inspector().root().create_child("workspaces");
        WorkspacesInspect {
            active: node.create_uint("active", 0),
            states: node.create_string("states", ""),
            _node: node,
        }
    }
}

#[derive(Clone, Debug)]
pub enum Message {
    /// A8 phase 4a (E2a): something the fasync worker learned.
    Shell(winit_fuchsia_runtime::shell::ShellEvent),
    /// A8 phase 4b: the measured bounds of one applet's slot.
    AppletSlot(String, Option<Rectangle>),
    /// F0: the applet layout from the configuration.
    AppletLayout(settings::Applets),
    /// F0: a relaunch delay ran out, for this embedding of this applet.
    Relaunch(&'static str, u64),
    /// The system-menu button was pressed: measure it, then open.
    SystemMenu,
    /// A12b: the layout indicator was pressed: measure it, open the list
    /// under it; a row of the list was pressed.
    Layouts,
    LayoutsAnchor(Option<Rectangle>),
    SetLayout(String),
    MenuAnchor(Option<Rectangle>),
    /// A row of the menu was activated.
    MenuEntry(menu::Entry),
    /// Back out of a nested page.
    MenuBack,
    MenuClosed(window::Id),
    /// The window manager gave the bar a different size (logical).
    Resized(window::Id, cosmic::iced::Size),
    /// SEC3 §7: the `<<` button: measure it, open the overflow under it,
    /// and embed the overflowed applets once the popup's view is known.
    Overflow,
    OverflowAnchor(Option<Rectangle>),
    OverflowKoid(window::Id, Option<u64>),
    /// F3: the power button was pressed while the session is active: ask
    /// whether to shut down (the menu's confirmation page).
    PowerButton,
    /// F6: the workspace indicator: a click, where the pointer is, the hover
    /// timer, its measurement.
    WsSwitch(u32),
    /// The rectangle the pointer is over now (`None`: a gap, or left).
    WsHover(Option<u32>),
    /// The pointer moved on the bar's window (`None`: it left).
    WsPointer(window::Id, Option<cosmic::iced::Point>),
    WsBounds(Option<Rectangle>),
    WsHoverDue(u32, u64),
    WsLabelAt(u32, Option<Rectangle>),
}

/// A menu's rows on the popup's surface, as high as they need.
fn menu_surface<'a>(
    items: cosmic::widget::Column<'a, Message, cosmic::Theme>,
    id: id::Id,
) -> Element<'a, Message> {
    // Autosized in height (E4 §14): `menu::height` is only the size the
    // popup opens at and the `Reposition` on a page change is only its
    // guess; the truth is this container's measured height, which the
    // toolkit asks the window manager for on every redraw that differs.
    // The scrollable caps it so a long page scrolls instead of growing
    // past the display.
    let surface = container(cosmic::widget::scrollable(items))
        .padding(menu::PADDING as u16)
        .width(Length::Fill)
        // Transcribed from libcosmic's `applet::popup_container`
        // (`applet/mod.rs:371-388`) rather than invented: the **surface**
        // colour (`background.base`), its `on` for text, a one-pixel
        // divider border, and `radius_m`.
        //
        // `radius_m` is not a detail. The window manager cuts this popup's
        // drop shadow at `[theme] popup_corner_radius`, which is 16 =
        // `radius_m` precisely so the shadow's inner arc meets the
        // client's corner (A8 §17.1). `Container::List` rounds at
        // `radius_s` (8), so the two disagreed by eight pixels at every
        // corner -- C6 §10's crescent, in its third place.
        .class(cosmic::style::Container::custom(|theme| {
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
        }));
    cosmic::widget::autosize::autosize(surface, id)
        .auto_width(false)
        .max_height(MENU_MAX_HEIGHT)
        .into()
}

impl Panel {
    /// F7: ask the worker to send a `Session` verb; a refusal comes back
    /// as `ShellEvent::SessionRefused`.
    fn session(&self, verb: winit_fuchsia_runtime::shell::SessionVerb) {
        if let Err(e) = winit_fuchsia_runtime::shell::request(
            winit_fuchsia_runtime::shell::Request::Session(verb),
        ) {
            log::warn!("F7: {verb:?} request failed: {e}");
        }
    }

    /// A menu's placement for a given size: under its button, hanging from
    /// the bar's bottom edge.
    fn menu_positioner(
        &self,
        b: Rectangle,
        size: (u32, u32),
    ) -> winit_fuchsia_runtime::popup::Positioner {
        winit_fuchsia_runtime::popup::Positioner {
            offset_y: winit_fuchsia_runtime::popup::bar_menu_gap(),
            ..winit_fuchsia_runtime::popup::Positioner::menu_under(
                (b.x as u32, 0, b.width as u32, self.height.round() as u32),
                size,
            )
        }
    }

    /// Slot 1: the system menu, at the start -- the macOS position.
    ///
    /// The bar's corner opens it too, up to both edges of the display, where a
    /// pointer thrown at the corner lands.
    fn system_menu(&self) -> Element<'_, Message> {
        let button = container(
            button::icon(icon::from_name("camellia-logo-symbolic").size(16))
                .on_press(Message::SystemMenu),
        )
        .id(menu_anchor_id());
        mouse_area(
            container(button)
                .padding(cosmic::iced::Padding::ZERO.left(EDGE_PADDING))
                .height(Length::Fill)
                .align_y(Alignment::Center),
        )
        .on_press(Message::SystemMenu)
        .into()
    }

    /// The system menu's contents, drawn into its popup.
    ///
    /// The popup is a separate Flatland view placed by the window manager, so
    /// this is **not** clipped by the 36-pixel bar -- which is the entire
    /// reason A8 phase 3's popup class exists, and the first time a popup has
    /// been anchored to a **shell surface** rather than a window.
    fn view_system_menu(&self) -> Element<'_, Message> {
        let spacing = cosmic::theme::spacing();
        let mut items = cosmic::widget::column::with_capacity(12).spacing(menu::ROW_SPACING as u16);

        if let Some(title) = menu::title(self.menu_page) {
            items = items.push(
                button::custom(
                    row![icon::from_name("go-previous-symbolic").size(16), text::heading(title),]
                        .spacing(spacing.space_xs)
                        .align_y(Alignment::Center),
                )
                .on_press(Message::MenuBack)
                .width(Length::Fill)
                .height(Length::Fixed(menu::ROW_H as f32))
                .class(cosmic::theme::Button::AppletMenu),
            );
            items = items.push(divider::horizontal::light());
        }

        let rows = menu::rows(self.menu_page);
        if rows.is_empty() {
            items = items.push(
                container(text::body(fl!("nothing-here")))
                    .padding(spacing.space_s)
                    .width(Length::Fill)
                    .height(Length::Fixed(menu::EMPTY_H as f32))
                    .center_x(Length::Fill),
            );
        }
        for r in rows {
            if r.entry == menu::Entry::Divider {
                items = items.push(divider::horizontal::light());
                continue;
            }
            let mut content =
                row![icon::from_name(r.icon).size(16), text::body(r.label).width(Length::Fill),]
                    .spacing(spacing.space_xs)
                    .align_y(Alignment::Center);
            // A chevron on anything that descends, so a drill-down row is
            // distinguishable from an action before it is pressed.
            if matches!(r.entry, menu::Entry::Open(_)) {
                content = content.push(icon::from_name("go-next-symbolic").size(16));
            }
            items = items.push(
                button::custom(content)
                    .on_press(Message::MenuEntry(r.entry))
                    .width(Length::Fill)
                    .height(Length::Fixed(menu::ROW_H as f32))
                    // **`Button::AppletMenu` is what libcosmic's own applet
                    // menus use** (`applet/mod.rs:609`), and it is the answer
                    // to both earlier attempts: it paints `text_button` (clear
                    // at rest, highlighting on hover) *and* explicitly writes
                    // `background.on` for text and icons -- which is what
                    // `Button::Transparent` failed to do, since its
                    // `TRANSPARENT_COMPONENT.on` is `rgba(0,0,0,0)`.
                    //
                    // `Button::MenuItem` was the other attempt: it paints
                    // `component.base`, a **raised** surface colour, so every
                    // row was a filled tile and matching the container to it
                    // made the whole menu that lighter grey.
                    .class(cosmic::theme::Button::AppletMenu),
            );
        }

        menu_surface(items, menu_autosize_id())
    }

    /// Slot 2: the workspace indicator, beside it.
    ///
    /// Absent until E0 has answered once. A panel that shows "1/4" before it
    /// knows would be lying for one frame, and the empty space is not
    /// noticeable at this size.
    /// F6: one numbered rectangle per workspace -- the current one filled
    /// with the accent, one with a visible window tinted, an empty one a
    /// dimmed number. A click switches; the wheel steps; a hover labels.
    fn workspaces(&self) -> Element<'_, Message> {
        let Some(w) = self.workspaces else {
            return cosmic::widget::space::horizontal().width(Length::Shrink).into();
        };
        let visible = workspaces::visible(&self.windows, w.count);
        let mut rects =
            row::with_capacity(visible.len()).spacing(WS_GAP).align_y(Alignment::Center);
        for (i, look) in workspaces::looks(w.active, &visible).into_iter().enumerate() {
            let i = i as u32;
            rects = rects.push(
                mouse_area(
                    container(text::caption((i + 1).to_string()))
                        .id(ws_rect_id(i))
                        .width(Length::Fixed(WS_RECT.0))
                        .height(Length::Fixed(WS_RECT.1))
                        .center_x(Length::Fixed(WS_RECT.0))
                        .center_y(Length::Fixed(WS_RECT.1))
                        .class(ws_style(look)),
                )
                .on_press(Message::WsSwitch(i)),
            );
        }
        // The hover and the wheel are worked out from the window's own pointer
        // events and the indicator's measured bounds (`WsPointer`, `WsWheel`),
        // not from a surrounding `mouse_area`: a rectangle's press captures the
        // events that follow it, which a surrounding area then never sees (the
        // fork's `mouse_area` stops at a captured event).
        container(rects).id(ws_row_id()).into()
    }

    /// F6: the hover label for workspace `index`.
    fn ws_label_text(&self, index: u32) -> String {
        let count = self.workspaces.map_or(0, |w| w.count);
        let visible = workspaces::visible(&self.windows, count);
        workspaces::label(index, visible.get(index as usize).copied().unwrap_or(0))
    }

    /// F6: measure the indicator again (its place moves with the start
    /// group). Not while the system menu is open (A8 §17.9's traversal
    /// hazard).
    fn measure_workspaces(&self) -> Task<Message> {
        if self.menu_window.is_some() {
            return Task::none();
        }
        cosmic::iced::widget::container::visible_bounds(ws_row_id())
            .map(|b| cosmic::Action::App(Message::WsBounds(b)))
    }

    fn close_ws_label(&mut self) -> Task<Message> {
        match self.ws_label.take() {
            Some((id, _)) => winit_fuchsia_runtime::popup::destroy_popup(id),
            None => Task::none(),
        }
    }

    /// F6: `root/workspaces`, what the scenario waits on.
    fn publish_workspaces(&self) {
        let Some(w) = self.workspaces else { return };
        let looks = workspaces::looks(w.active, &workspaces::visible(&self.windows, w.count));
        self.ws_inspect.active.set(u64::from(w.active));
        self.ws_inspect.states.set(&looks.iter().map(|l| l.name()).collect::<Vec<_>>().join(","));
    }

    /// A12: the keyboard-layout indicator, in the end group before the
    /// applets: the layout's code, small. Pressing it opens the list (A12b).
    /// A panel **slot** rather than an applet, on purpose: `WindowManager` is
    /// offered to `#shell` only, and this is not a reason to offer that
    /// privilege onward (A12 §3.5). Absent until `WatchLayout` has answered
    /// once.
    fn layout(&self) -> Element<'_, Message> {
        match &self.layouts {
            Some(layouts) => container(
                button::custom(text::caption(layouts.label.clone()))
                    .on_press(Message::Layouts)
                    .class(cosmic::theme::Button::AppletMenu),
            )
            .id(layouts_button_id())
            .into(),
            None => cosmic::widget::space::horizontal().width(Length::Shrink).into(),
        }
    }

    /// A12b: the installed layouts, the active one ticked.
    fn view_layouts(&self) -> Element<'_, Message> {
        let rows = self.layouts.as_ref().map(layouts::Layouts::rows).unwrap_or_default();
        let mut items =
            cosmic::widget::column::with_capacity(rows.len()).spacing(menu::ROW_SPACING as u16);
        for r in rows {
            // The tick's place is kept, so the names line up.
            let tick: Element<'_, Message> = if r.active {
                icon::from_name("object-select-symbolic").size(16).into()
            } else {
                cosmic::widget::space::horizontal().width(Length::Fixed(16.0)).into()
            };
            items = items.push(
                button::custom(
                    row![tick, text::body(r.title).width(Length::Fill)]
                        .spacing(cosmic::theme::spacing().space_xs)
                        .align_y(Alignment::Center),
                )
                .on_press(Message::SetLayout(r.name))
                .width(Length::Fill)
                .height(Length::Fixed(menu::ROW_H as f32))
                .class(cosmic::theme::Button::AppletMenu),
            );
        }
        menu_surface(items, layouts_autosize_id())
    }

    /// F0: one zone's applets, in order -- a hole per applet, of its width.
    ///
    /// The panel draws nothing in a slot: an applet viewport is a child of
    /// the window's root transform, so it composites *above* the panel's own
    /// image, and the panel's job is to leave a hole of the right size in
    /// the right place. Until the applet's view exists the slot is empty: a
    /// "not running" label flashed on every launch while the applet started,
    /// which is the common case, to cover the rare one.
    fn zone(&self, zone: applets::Zone) -> Element<'_, Message> {
        self.slots_of(self.applet_layout.zone(zone))
    }

    /// The holes for these applets, in order.
    fn slots_of(&self, names: &[&'static str]) -> Element<'_, Message> {
        let mut slots =
            row::with_capacity(names.len()).spacing(APPLET_SPACING).align_y(Alignment::Center);
        for name in names {
            // F8: a refused applet leaves no hole.
            if self.slots.get(name).is_some_and(|s| s.refused) {
                continue;
            }
            if let Some((width, _)) = applets::lookup(name, &self.installed) {
                slots = slots.push(self.applet_slot(name, width));
            }
        }
        slots.into()
    }

    /// The hole one applet's view fills.
    fn applet_slot<'a>(&self, name: &str, width: f32) -> Element<'a, Message> {
        container(cosmic::widget::space::horizontal().width(Length::Fixed(width)))
            .id(applet_slot_id(name))
            .width(Length::Fixed(width))
            .height(Length::Fixed(applets::SLOT_HEIGHT))
            .center_y(Length::Fill)
            .into()
    }

    /// F0: start one applet's embedding, and remember when, for its relaunch
    /// policy's uptime.
    fn embed(&mut self, name: &'static str) {
        let Some(slot) = self.slots.get_mut(name) else { return };
        slot.ready = false;
        slot.started = std::time::Instant::now();
        slot.generation += 1;
        if let Some(i) = self.applets_inspect.applet(name) {
            i.ready.set(0);
            i.embeddings_total.add(1);
            i.gave_up.set(0);
            i.refused.set("");
        }
        let source = match applets::lookup(name, &self.installed) {
            Some((_, applets::Source::App)) => winit_fuchsia_runtime::shell::AppletSource::App,
            _ => winit_fuchsia_runtime::shell::AppletSource::Child,
        };
        // SEC3 §7: an overflowed applet goes in the overflow popup.
        let window = if self.overflow.contains(&name) {
            match self.overflow_koid {
                Some(koid) => Some(koid),
                None => return,
            }
        } else {
            None
        };
        if let Err(e) = winit_fuchsia_runtime::shell::request(
            winit_fuchsia_runtime::shell::Request::EmbedApplet {
                name: name.to_string(),
                source,
                window,
            },
        ) {
            log::warn!("F0: could not start the {name} applet: {e}");
        }
    }

    /// F0: measure every placed applet's slot again -- after a layout change
    /// moved them. Each answer places its applet (`AppletSlot`).
    fn measure_slots(&self) -> Task<Message> {
        Task::batch(self.slots.iter().filter(|(_, s)| s.ready).map(|(name, _)| {
            let name = name.to_string();
            cosmic::iced::widget::container::visible_bounds(applet_slot_id(&name))
                .map(move |b| cosmic::Action::App(Message::AppletSlot(name.clone(), b)))
        }))
    }

    /// F0: a new layout -- start what it adds, stop what it drops, give
    /// another chance to anything given up, and re-place the rest.
    fn apply_layout(&mut self, applets_now: settings::Applets) -> Task<Message> {
        let settings::Applets { layout, installed } = applets_now;
        self.full_layout = layout;
        self.installed = installed;
        for i in &self.installed {
            self.applets_inspect.ensure(i.name);
        }
        self.refresh_bar()
    }

    /// SEC3 §7: what the bar shows of the configured layout, given its
    /// width: installed applets beyond a third of it overflow. A change of
    /// the overflow closes its popup (its applets are re-embedded where they
    /// now belong).
    fn refresh_bar(&mut self) -> Task<Message> {
        let overflow = applets::overflow(
            &self.full_layout,
            &self.installed,
            self.width,
            f32::from(APPLET_SPACING),
        );
        let closed = if overflow != self.overflow {
            if !overflow.is_empty() {
                log::info!("SEC3: installed applets beyond a third of the bar: {overflow:?}");
            }
            let closed = self.close_overflow(self.overflow_window);
            self.overflow = overflow;
            closed
        } else {
            Task::none()
        };
        self.applets_inspect.overflow.set(self.overflow.len() as u64);
        for i in &self.installed {
            if let Some(n) = self.applets_inspect.applet(i.name) {
                n.overflowed.set(u64::from(self.overflow.contains(&i.name)));
            }
        }
        let layout = self.full_layout.without(&self.overflow);
        Task::batch([closed, self.show_layout(layout)])
    }

    /// F0: show `layout` -- start what it adds, stop what it drops, give
    /// another chance to anything given up, and re-place the rest.
    fn show_layout(&mut self, layout: applets::Layout) -> Task<Message> {
        let changes = applets::diff(&self.applet_layout, &layout);
        self.applet_layout = layout;
        self.applets_inspect.layout.set(&format!("{:?}", self.applet_layout));
        let known: Vec<&'static str> = applets::CATALOGUE
            .iter()
            .map(|a| a.name)
            .chain(self.installed.iter().map(|i| i.name))
            .collect();
        for name in known {
            if let Some(i) = self.applets_inspect.applet(name) {
                let shown = self.applet_layout.contains(name);
                i.shown.set(u64::from(shown));
                if !shown {
                    i.ready.set(0);
                    i.failures.set(0);
                    i.gave_up.set(0);
                }
            }
        }
        for name in changes.stop {
            self.slots.remove(name);
            if let Err(e) = winit_fuchsia_runtime::shell::request(
                winit_fuchsia_runtime::shell::Request::RemoveApplet { name: name.to_string() },
            ) {
                log::warn!("F0: could not remove the {name} applet: {e}");
            }
        }
        // Given up, or (F8) refused: the applets changed, so once more.
        let retry: Vec<&'static str> = self
            .slots
            .iter_mut()
            .filter(|(_, s)| s.policy.gave_up() || s.refused)
            .map(|(name, s)| {
                s.policy.reset();
                s.refused = false;
                *name
            })
            .collect();
        for name in changes.start {
            self.slots.insert(name, Slot::new());
            self.embed(name);
        }
        for name in retry {
            log::info!("F0: the layout names {name} again; trying it once more");
            self.embed(name);
        }
        // F6: the start zone may have moved the workspace indicator.
        Task::batch([self.measure_slots(), self.measure_workspaces()])
    }

    /// SEC3 §7: close the overflow popup (`id`: it is still open and must be
    /// destroyed; `None`: it has closed) and stop its applets.
    fn close_overflow(&mut self, id: Option<window::Id>) -> Task<Message> {
        if self.overflow_window.is_none() {
            return Task::none();
        }
        self.overflow_window = None;
        self.overflow_koid = None;
        for name in self.overflow.clone() {
            self.slots.remove(name);
            if let Some(i) = self.applets_inspect.applet(name) {
                i.ready.set(0);
            }
            if let Err(e) = winit_fuchsia_runtime::shell::request(
                winit_fuchsia_runtime::shell::Request::RemoveApplet { name: name.to_string() },
            ) {
                log::warn!("SEC3: could not remove the overflowed {name} applet: {e}");
            }
        }
        log::info!("SEC3: the overflow closed");
        match id {
            Some(id) => winit_fuchsia_runtime::popup::destroy_popup(id),
            None => Task::none(),
        }
    }

    /// SEC3 §7: the overflow popup's size, logical: its applets in a row.
    fn overflow_size(&self) -> (u32, u32) {
        let widths: f32 = self
            .overflow
            .iter()
            .filter_map(|n| applets::lookup(n, &self.installed).map(|(w, _)| w))
            .sum();
        let gaps = f32::from(APPLET_SPACING) * self.overflow.len().saturating_sub(1) as f32;
        let pad = 2.0 * f32::from(OVERFLOW_PADDING);
        ((widths + gaps + pad).ceil() as u32, (applets::SLOT_HEIGHT + pad).ceil() as u32)
    }

    /// SEC3 §7: the `<<` button leading the right group, when anything
    /// overflows.
    fn overflow_button(&self) -> Element<'_, Message> {
        container(
            button::icon(overflow_icon())
                .on_press(Message::Overflow)
                .class(cosmic::theme::Button::AppletIcon),
        )
        .id(overflow_button_id())
        .width(Length::Fixed(applets::OVERFLOW_BUTTON_WIDTH))
        .center_x(Length::Fixed(applets::OVERFLOW_BUTTON_WIDTH))
        .into()
    }

    /// SEC3 §7: the overflow popup: its applets' holes, in a row.
    fn view_overflow(&self) -> Element<'_, Message> {
        container(self.slots_of(&self.overflow))
            .padding(OVERFLOW_PADDING)
            .width(Length::Fill)
            .height(Length::Fill)
            .center_y(Length::Fill)
            .class(cosmic::style::Container::custom(|theme| {
                let cosmic = theme.cosmic();
                let surface = cosmic.background(theme.transparent);
                cosmic::iced::widget::container::Style {
                    background: Some(cosmic::iced::Background::Color(cosmic::iced::Color::from(
                        surface.base,
                    ))),
                    border: cosmic::iced::Border {
                        radius: cosmic.corner_radii.radius_s.into(),
                        width: 1.0,
                        color: cosmic::iced::Color::from(surface.divider),
                    },
                    ..Default::default()
                }
            }))
            .into()
    }

    /// F0: an applet went away. Relaunch it after the policy's delay, or give
    /// it up -- unless the layout has since dropped it.
    fn applet_gone(
        &mut self,
        name: &str,
        reason: winit_fuchsia_runtime::shell::AppletGoneReason,
    ) -> Task<Message> {
        let Some(name) = self.slots.keys().copied().find(|n| *n == name) else {
            log::info!("F0: applet {name} gone ({reason:?}); no longer shown");
            return Task::none();
        };
        let Some(slot) = self.slots.get_mut(name) else { return Task::none() };
        slot.ready = false;
        // F8: refused by the app host -- no hole, and no relaunch until the
        // applets change.
        if let winit_fuchsia_runtime::shell::AppletGoneReason::Refused(why) = &reason {
            slot.refused = true;
            if let Some(i) = self.applets_inspect.applet(name) {
                i.ready.set(0);
                i.refused.set(why);
            }
            return Task::none();
        }
        if reason == winit_fuchsia_runtime::shell::AppletGoneReason::TimedOut {
            if let Some(i) = self.applets_inspect.applet(name) {
                i.timed_out_total.add(1);
            }
        }
        let uptime_ms = u64::try_from(slot.started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let next = slot.policy.on_exit(uptime_ms);
        if let Some(i) = self.applets_inspect.applet(name) {
            i.ready.set(0);
            i.failures.set(u64::from(slot.policy.failures()));
            i.gave_up.set(u64::from(slot.policy.gave_up()));
        }
        match next {
            Some(delay_ms) => {
                log::warn!(
                    "F0: applet {name} gone after {uptime_ms} ms ({reason:?}); relaunching in {delay_ms} ms \
                     (failure {})",
                    slot.policy.failures()
                );
                let generation = slot.generation;
                Task::perform(
                    winit_fuchsia_runtime::shell::delay(std::time::Duration::from_millis(delay_ms)),
                    move |()| cosmic::Action::App(Message::Relaunch(name, generation)),
                )
            }
            None => {
                log::error!(
                    "F0: applet {name} failed {} times in a row ({reason:?}); giving up until the \
                     layout names it again",
                    slot.policy.failures()
                );
                Task::none()
            }
        }
    }
}

impl Application for Panel {
    type Executor = cosmic::executor::Default;
    type Flags = ();
    type Message = Message;
    const APP_ID: &'static str = "org.camelliadesktop.Panel";

    fn core(&self) -> &Core {
        &self.core
    }

    fn core_mut(&mut self) -> &mut Core {
        &mut self.core
    }

    fn init(mut core: Core, _flags: ()) -> (Self, Task<Message>) {
        // **The panel is chrome, not a window**, and `cosmic::app::run` does
        // not know that: `view_main` unconditionally prepends a `header_bar()`
        // when `show_headerbar` is set (`app/mod.rs:775`) and pads the content
        // by `border_padding` when `content_container` is. libcosmic's header
        // is 47 logical pixels, which is **more than the whole panel**, so the
        // first FEMU run showed the window manager's background rect and
        // nothing else -- the row was laid out below the visible area.
        //
        // These are the flags `cosmic::applet::run` sets for exactly this
        // reason (`applet/mod.rs:558-563`). Camellia cannot use that entry
        // point -- it is Wayland-only (A8 design SS17.10 tier 2) -- so a shell
        // client sets them itself. Anything embedded in a strip rather than
        // given a window of its own needs this same block.
        core.window.show_headerbar = false;
        core.window.content_container = false;
        core.window.sharp_corners = true;
        core.window.show_maximize = false;
        core.window.show_minimize = false;
        core.window.show_close = false;
        core.window.use_template = false;
        core.window.border_padding = Some(0);
        // F0: the applets come from the configuration's layout; its first
        // answer starts them (`Message::AppletLayout`). Started here, before
        // any subscription runs, as the dock and launcher start theirs.
        settings::start();
        // F3: the power button's presses (the accounts daemon's).
        power_button::start();
        (
            Panel {
                core,
                workspaces: None,
                menu_window: None,
                windows: Vec::new(),
                ws_hover: None,
                ws_hover_generation: 0,
                ws_label: None,
                ws_bounds: None,
                ws_pointer: None,
                ws_inspect: WorkspacesInspect::new(),
                menu_page: menu::Page::Root,
                menu_anchor: None,
                layouts: None,
                layouts_window: None,
                height: winit_fuchsia_runtime::initial_logical_size()
                    .map(|(_, h)| h)
                    .unwrap_or(PANEL_HEIGHT),
                width: winit_fuchsia_runtime::initial_logical_size().map(|(w, _)| w).unwrap_or(0.0),
                full_layout: applets::Layout::default(),
                overflow: Vec::new(),
                overflow_window: None,
                overflow_koid: None,
                applet_layout: applets::Layout::default(),
                installed: Vec::new(),
                slots: Default::default(),
                applets_inspect: AppletsInspect::new(),
            },
            // E2a: start the hanging get. It runs for the life of the process
            // on the fasync worker, and its answers arrive through the
            // subscription below.
            Task::done(cosmic::Action::App(Message::Shell(
                winit_fuchsia_runtime::shell::ShellEvent::Workspaces { count: 0, active: 0 },
            )))
            .chain(Task::future(async {
                use winit_fuchsia_runtime::shell::{Request, request};
                if let Err(e) = request(Request::WatchWorkspaces) {
                    log::warn!("E2a: could not start the workspace watch: {e}");
                }
                // F6: and every window, for which workspaces are occupied.
                if let Err(e) = request(Request::WatchWindows) {
                    log::warn!("F6: could not start the windows watch: {e}");
                }
                // A12: and the layout watch, for the indicator.
                if let Err(e) = request(Request::WatchLayout) {
                    log::warn!("A12: could not start the layout watch: {e}");
                }
                cosmic::Action::None
            })),
        )
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Shell(event) => {
                use winit_fuchsia_runtime::shell::ShellEvent;
                match event {
                    // `count == 0` is the priming message `init` sends so the
                    // request runs; it carries no information.
                    ShellEvent::Workspaces { count, .. } if count == 0 => {}
                    ShellEvent::Workspaces { count, active } => {
                        let count_changed = self.workspaces.is_some_and(|w| w.count != count);
                        self.workspaces = Some(Workspaces { count, active });
                        self.publish_workspaces();
                        if count_changed {
                            return Task::batch([self.measure_workspaces(), self.refresh_bar()]);
                        }
                        return self.measure_workspaces();
                    }
                    ShellEvent::Windows(windows) => {
                        self.windows = windows;
                        self.publish_workspaces();
                    }
                    ShellEvent::Layout { name, label, order } => {
                        self.layouts = Some(layouts::Layouts { active: name, label, order });
                    }
                    // E4: the launcher's feed; the panel does not ask for it.
                    ShellEvent::ShellVisible(_) => {}
                    // E6: the panel sets none of its own properties.
                    ShellEvent::ShellProperties(_) => {}
                    ShellEvent::Launched { id, error: Some(e) } => {
                        log::warn!("E2: launching {id} failed: {e}");
                    }
                    ShellEvent::Launched { id, error: None } => {
                        log::info!("E2: launched {id}");
                    }
                    ShellEvent::AppletReady { name } => {
                        log::info!("F1: applet {name} is up; measuring its slot");
                        match self.slots.get_mut(name.as_str()) {
                            Some(slot) => slot.ready = true,
                            None => return Task::none(),
                        }
                        if let Some(i) = self.applets_inspect.applet(&name) {
                            i.ready.set(1);
                        }
                        // Measure only now: before the applet's view exists
                        // there is nowhere to put the answer, and the
                        // placeholder and the hole are the same size anyway.
                        let slot = applet_slot_id(&name);
                        return cosmic::iced::widget::container::visible_bounds(slot).map(
                            move |b| cosmic::Action::App(Message::AppletSlot(name.clone(), b)),
                        );
                    }
                    // F7: an app declined to close: ask, under the
                    // button, whether to go ahead anyway.
                    // BR1: the panel embeds no interactive child viewport.
                    ShellEvent::ChildViewportPressed { .. } => {}
                    ShellEvent::SessionRefused { verb, why } => {
                        let page = match why {
                            winit_fuchsia_runtime::shell::SessionRefusal::AppsStillOpen => {
                                menu::refusal_page(verb)
                            }
                            winit_fuchsia_runtime::shell::SessionRefusal::Other => None,
                        };
                        if let Some(page) = page {
                            log::info!("F7: {verb:?} stopped by an app; asking");
                            self.menu_page = page;
                            if self.menu_window.is_none() {
                                if let Some(b) = self.menu_anchor {
                                    return self.update(Message::MenuAnchor(Some(b)));
                                }
                                return cosmic::iced::widget::container::visible_bounds(
                                    menu_anchor_id(),
                                )
                                .map(|b| cosmic::Action::App(Message::MenuAnchor(b)));
                            }
                        }
                    }
                    ShellEvent::AppletGone { name, reason } => {
                        return self.applet_gone(&name, reason);
                    }
                }
            }
            Message::AppletLayout(layout) => return self.apply_layout(layout),
            Message::Relaunch(name, generation) => {
                let current = self.slots.get(name).map(|s| s.generation);
                // SEC3 §7: an overflowed applet only while its popup is open.
                let placed = self.applet_layout.contains(name)
                    || (self.overflow.contains(&name) && self.overflow_koid.is_some());
                if current == Some(generation) && placed {
                    log::info!("F0: relaunching applet {name}");
                    self.embed(name);
                }
            }
            Message::AppletSlot(name, bounds) => {
                let Some(b) = bounds else {
                    log::warn!("F1: the {name} applet slot has no visible bounds");
                    return Task::none();
                };
                // **Device pixels.** Flatland places in display coordinates
                // while every measurement iced can make is logical -- the same
                // conversion `popup::open` performs, done here because the rect
                // comes from a widget the panel measured itself.
                let scale = winit_fuchsia_runtime::ui_scale();
                let px = |v: f32| (v * scale).round();
                if let Err(e) = winit_fuchsia_runtime::shell::request(
                    winit_fuchsia_runtime::shell::Request::PlaceApplet {
                        name: name.clone(),
                        x: px(b.x) as i32,
                        y: px(b.y) as i32,
                        width: px(b.width) as u32,
                        height: px(b.height) as u32,
                    },
                ) {
                    log::warn!("F1: could not place the {name} applet: {e}");
                }
            }
            Message::Layouts => {
                if let Some(id) = self.layouts_window.take() {
                    return winit_fuchsia_runtime::popup::destroy_popup(id);
                }
                return cosmic::iced::widget::container::visible_bounds(layouts_button_id())
                    .map(|b| cosmic::Action::App(Message::LayoutsAnchor(b)));
            }
            Message::LayoutsAnchor(bounds) => {
                let (Some(b), Some(parent), Some(layouts)) =
                    (bounds, self.core.main_window_id(), &self.layouts)
                else {
                    log::warn!("A12b: the layout indicator has no visible bounds");
                    return Task::none();
                };
                if self.layouts_window.is_some() {
                    return Task::none();
                }
                let positioner = self.menu_positioner(b, (LAYOUTS_WIDTH, layouts.height()));
                let id = window::Id::unique();
                self.layouts_window = Some(id);
                return winit_fuchsia_runtime::popup::get_popup(
                    winit_fuchsia_runtime::popup::PopupSettings::new(parent, id, positioner),
                );
            }
            Message::SetLayout(name) => {
                if let Err(e) = winit_fuchsia_runtime::shell::request(
                    winit_fuchsia_runtime::shell::Request::SetLayout { name },
                ) {
                    log::warn!("A12b: SetLayout request failed: {e}");
                }
                if let Some(id) = self.layouts_window.take() {
                    return winit_fuchsia_runtime::popup::destroy_popup(id);
                }
            }
            Message::SystemMenu => {
                // Pressing it again while it is open closes it, which is what
                // every menu button does.
                if let Some(id) = self.menu_window.take() {
                    return winit_fuchsia_runtime::popup::destroy_popup(id);
                }
                // F6: one popup at a time; a workspace label gives way.
                if self.ws_label.is_some() {
                    self.ws_hover = None;
                    return self
                        .close_ws_label()
                        .chain(Task::done(cosmic::Action::App(Message::SystemMenu)));
                }
                self.menu_page = menu::Page::Root;
                if let Some(b) = self.menu_anchor {
                    return self.update(Message::MenuAnchor(Some(b)));
                }
                // Measure the button first: the anchor rectangle has to be
                // real, or the menu appears somewhere rather than under it.
                return cosmic::iced::widget::container::visible_bounds(menu_anchor_id())
                    .map(|b| cosmic::Action::App(Message::MenuAnchor(b)));
            }
            Message::PowerButton => {
                log::info!("F3: the power button; asking whether to shut down");
                self.menu_page = menu::Page::Confirm(menu::Action::Shutdown);
                if self.menu_window.is_some() {
                    // Open already: the page changes (autosize re-places it).
                    return Task::none();
                }
                if let Some(b) = self.menu_anchor {
                    return self.update(Message::MenuAnchor(Some(b)));
                }
                return cosmic::iced::widget::container::visible_bounds(menu_anchor_id())
                    .map(|b| cosmic::Action::App(Message::MenuAnchor(b)));
            }
            Message::MenuAnchor(bounds) => {
                let Some(b) = bounds else {
                    log::warn!("E2: the system menu button has no visible bounds");
                    return Task::none();
                };
                self.menu_anchor = Some(b);
                log::info!(
                    "E2: system menu anchor {}x{} at ({}, {}) logical, scale {}",
                    b.width,
                    b.height,
                    b.x,
                    b.y,
                    winit_fuchsia_runtime::ui_scale()
                );
                // The libcosmic shape (E4 §15): a `window::Id` of our own, a
                // positioner, `get_popup`; the menu is rendered in
                // `view_window(id)` and closed with `destroy_popup(id)`.
                //
                // **The bar's bottom edge, not the button's.** The button is
                // inset within the strip, so anchoring to its own bounds hung
                // the menu a couple of pixels higher than an applet's menu,
                // which anchors to its whole surface -- two menus under one bar
                // at two different heights, which reads as a mistake. The x and
                // the width are still the button's: that is what puts the menu
                // *under* it. `menu::height` is the size it opens at;
                // `autosize` in the view is the truth (§14).
                let Some(parent) = self.core.main_window_id() else { return Task::none() };
                let positioner =
                    self.menu_positioner(b, (MENU_WIDTH, menu::height(self.menu_page)));
                let id = window::Id::unique();
                self.menu_window = Some(id);
                return winit_fuchsia_runtime::popup::get_popup(
                    winit_fuchsia_runtime::popup::PopupSettings::new(parent, id, positioner),
                );
            }
            // A page change changes the height; `autosize` re-places the
            // popup from the new layout (§14), so nothing to do here.
            Message::MenuBack => self.menu_page = menu::Page::Root,
            Message::MenuEntry(entry) => match entry {
                menu::Entry::Divider => {}
                menu::Entry::Open(page) => self.menu_page = page,
                menu::Entry::Cancel => {
                    if let Some(id) = self.menu_window.take() {
                        return winit_fuchsia_runtime::popup::destroy_popup(id);
                    }
                }
                // F7: a confirmed Restart / Shut Down, or the same verb
                // again closing apps that declined.
                menu::Entry::Confirm(action) | menu::Entry::Anyway(action) => {
                    if let Some(verb) = menu::session_verb(action) {
                        let forced = matches!(entry, menu::Entry::Anyway(_));
                        self.session(if forced { verb.forced() } else { verb });
                    }
                    if let Some(id) = self.menu_window.take() {
                        return winit_fuchsia_runtime::popup::destroy_popup(id);
                    }
                }
                menu::Entry::Action(action) => {
                    // F7: Restart and Shut Down ask first, in the menu; the
                    // popup re-sizes to the page (`autosize`, E4 §14).
                    if let Some(page) = menu::confirm_page(action) {
                        self.menu_page = page;
                        return Task::none();
                    }
                    // F7: Lock and Log Out are `camellia.accounts.Session`
                    // verbs at once; the accounts daemon closes the apps and
                    // ends the session (f7 §2).
                    if let Some(verb) = menu::session_verb(action) {
                        self.session(verb);
                    }
                    match action {
                        // E4: the launcher is a toggleable shell surface;
                        // the window manager shows it.
                        menu::Action::Launcher => {
                            if let Err(e) = winit_fuchsia_runtime::shell::request(
                                winit_fuchsia_runtime::shell::Request::ToggleShellSurface {
                                    name: "launcher".into(),
                                },
                            ) {
                                log::warn!("E4: ToggleShellSurface request failed: {e}");
                            }
                        }
                        menu::Action::SystemSettings => {
                            // G6: the window manager launches it; the panel
                            // only asks.
                            if let Err(e) = winit_fuchsia_runtime::shell::request(
                                winit_fuchsia_runtime::shell::Request::OpenSettings,
                            ) {
                                log::warn!("G6: OpenSettings request failed: {e}");
                            }
                        }
                        menu::Action::Store => {
                            // P5: as Settings, the window manager launches it.
                            if let Err(e) = winit_fuchsia_runtime::shell::request(
                                winit_fuchsia_runtime::shell::Request::OpenStore,
                            ) {
                                log::warn!("P5: OpenStore request failed: {e}");
                            }
                        }
                        menu::Action::About => {
                            if let Err(e) = winit_fuchsia_runtime::shell::request(
                                winit_fuchsia_runtime::shell::Request::OpenAbout,
                            ) {
                                log::warn!("E2: OpenAbout request failed: {e}");
                            }
                        }
                        // F7: asked or sent above.
                        menu::Action::Restart
                        | menu::Action::Shutdown
                        | menu::Action::LockScreen
                        | menu::Action::LogOut => {}
                    }
                    if let Some(id) = self.menu_window.take() {
                        return winit_fuchsia_runtime::popup::destroy_popup(id);
                    }
                }
            },
            Message::Resized(id, size) => {
                if self.core.main_window_id() == Some(id) {
                    self.height = size.height;
                    let wider = self.width != size.width;
                    self.width = size.width;
                    // SEC3 §7: what fits in a third of the bar changes with it.
                    let relayout = if wider { self.refresh_bar() } else { Task::none() };
                    return Task::batch([self.measure_workspaces(), relayout]);
                }
            }
            Message::Overflow => {
                if let Some(id) = self.overflow_window {
                    return self.close_overflow(Some(id));
                }
                return cosmic::iced::widget::container::visible_bounds(overflow_button_id())
                    .map(|b| cosmic::Action::App(Message::OverflowAnchor(b)));
            }
            Message::OverflowAnchor(bounds) => {
                let (Some(b), Some(parent)) = (bounds, self.core.main_window_id()) else {
                    log::warn!("SEC3: the overflow button has no visible bounds");
                    return Task::none();
                };
                if self.overflow.is_empty() || self.overflow_window.is_some() {
                    return Task::none();
                }
                let (w, h) = self.overflow_size();
                let positioner = winit_fuchsia_runtime::popup::Positioner {
                    offset_y: winit_fuchsia_runtime::popup::bar_menu_gap(),
                    ..winit_fuchsia_runtime::popup::Positioner::menu_under(
                        (b.x as u32, 0, b.width as u32, self.height.round() as u32),
                        (w, h),
                    )
                };
                let id = window::Id::unique();
                self.overflow_window = Some(id);
                log::info!("SEC3: the overflow opens with {:?}", self.overflow);
                return winit_fuchsia_runtime::popup::get_popup(
                    winit_fuchsia_runtime::popup::PopupSettings::new(parent, id, positioner),
                )
                .chain(
                    winit_fuchsia_runtime::popup::window_koid(id)
                        .map(move |koid| cosmic::Action::App(Message::OverflowKoid(id, koid))),
                );
            }
            Message::OverflowKoid(id, koid) => {
                if self.overflow_window != Some(id) {
                    return Task::none();
                }
                let Some(koid) = koid else {
                    log::warn!("SEC3: the overflow popup has no view; closing it");
                    return self.close_overflow(Some(id));
                };
                self.overflow_koid = Some(koid);
                for name in self.overflow.clone() {
                    self.slots.insert(name, Slot::new());
                    self.embed(name);
                }
            }
            Message::MenuClosed(id) => {
                if self.overflow_window == Some(id) {
                    return self.close_overflow(None);
                }
                if self.menu_window == Some(id) {
                    self.menu_window = None;
                }
                if self.layouts_window == Some(id) {
                    self.layouts_window = None;
                }
                if self.ws_label.is_some_and(|(w, _)| w == id) {
                    self.ws_label = None;
                }
            }
            Message::WsSwitch(index) => {
                self.ws_hover = None;
                let close = self.close_ws_label();
                if let Err(e) = winit_fuchsia_runtime::shell::request(
                    winit_fuchsia_runtime::shell::Request::SwitchWorkspace { index },
                ) {
                    log::warn!("F6: SwitchWorkspace request failed: {e}");
                }
                return close;
            }
            Message::WsBounds(bounds) => self.ws_bounds = bounds,
            Message::WsPointer(window, position) => {
                // The bar's own window only: a popup's positions are its own.
                if self.core.main_window_id() != Some(window) {
                    return Task::none();
                }
                // A leave ends the hover but keeps the last position: the
                // window manager sends a wheel only to the surface the pointer
                // is over, and a popup opening can make the toolkit report a
                // leave in between.
                if position.is_some() {
                    self.ws_pointer = position;
                }
                let over = match (position, self.ws_bounds, self.workspaces) {
                    (Some(p), Some(b), Some(w)) if b.contains(p) => {
                        workspaces::index_at(p.x - b.x, w.count, WS_RECT.0, f32::from(WS_GAP))
                    }
                    _ => None,
                };
                return self.update(Message::WsHover(over));
            }
            Message::WsHover(over) => {
                // Only a change is news: a move within one rectangle is not.
                if self.ws_hover.map(|(i, _)| i) == over {
                    return Task::none();
                }
                let close = if self.ws_label.is_some_and(|(_, i)| Some(i) != over) {
                    self.close_ws_label()
                } else {
                    Task::none()
                };
                let Some(index) = over else {
                    self.ws_hover = None;
                    return close;
                };
                self.ws_hover_generation += 1;
                let generation = self.ws_hover_generation;
                self.ws_hover = Some((index, generation));
                return close.chain(Task::perform(
                    winit_fuchsia_runtime::shell::delay(WS_LABEL_DELAY),
                    move |()| cosmic::Action::App(Message::WsHoverDue(index, generation)),
                ));
            }
            Message::WsHoverDue(index, generation) => {
                // Still over it, and nothing else open: measure it, then label.
                if self.ws_hover == Some((index, generation))
                    && self.menu_window.is_none()
                    && self.layouts_window.is_none()
                    && self.ws_label.is_none()
                {
                    return cosmic::iced::widget::container::visible_bounds(ws_rect_id(index))
                        .map(move |b| cosmic::Action::App(Message::WsLabelAt(index, b)));
                }
            }
            Message::WsLabelAt(index, bounds) => {
                let Some(b) = bounds else { return Task::none() };
                if self.ws_hover.map(|(i, _)| i) != Some(index)
                    || self.menu_window.is_some()
                    || self.layouts_window.is_some()
                    || self.ws_label.is_some()
                {
                    return Task::none();
                }
                let Some(parent) = self.core.main_window_id() else { return Task::none() };
                let text = self.ws_label_text(index);
                let width = (text.chars().count() as u32 * 8 + 28).clamp(96, 320);
                let positioner = winit_fuchsia_runtime::popup::Positioner {
                    offset_y: winit_fuchsia_runtime::popup::bar_menu_gap(),
                    ..winit_fuchsia_runtime::popup::Positioner::menu_under(
                        (b.x as u32, 0, b.width as u32, self.height.round() as u32),
                        (width, WS_LABEL_H),
                    )
                };
                let id = window::Id::unique();
                self.ws_label = Some((id, index));
                return winit_fuchsia_runtime::popup::get_popup(
                    winit_fuchsia_runtime::popup::PopupSettings::new(parent, id, positioner),
                );
            }
        }
        Task::none()
    }

    /// The popup is a second window, so the panel needs `view_window`.
    fn view_window(&self, id: window::Id) -> Element<'_, Message> {
        if self.menu_window == Some(id) {
            return self.view_system_menu();
        }
        if self.layouts_window == Some(id) {
            return self.view_layouts();
        }
        if self.overflow_window == Some(id) {
            return self.view_overflow();
        }
        if let Some((w, index)) = self.ws_label {
            if w == id {
                return container(text::body(self.ws_label_text(index)))
                    .padding([4, 12])
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .center_y(Length::Fill)
                    .class(cosmic::style::Container::custom(|theme| {
                        let cosmic = theme.cosmic();
                        let surface = cosmic.background(theme.transparent);
                        cosmic::iced::widget::container::Style {
                            text_color: Some(cosmic::iced::Color::from(surface.on)),
                            background: Some(cosmic::iced::Background::Color(
                                cosmic::iced::Color::from(surface.base),
                            )),
                            border: cosmic::iced::Border {
                                radius: cosmic.corner_radii.radius_s.into(),
                                width: 1.0,
                                color: cosmic::iced::Color::from(surface.divider),
                            },
                            ..Default::default()
                        }
                    }))
                    .into();
            }
        }
        self.view()
    }

    /// One tick a second.
    ///
    /// `iced::time::every` did not exist under the `thread-pool` executor --
    /// `backend::default::time` was an empty module -- so this line is what A8
    /// phase 0 was for, and the first thing in Camellia to need it.
    fn subscription(&self) -> Subscription<Message> {
        Subscription::batch([
            // E2a: the worker's answers. `Subscription::run` is keyed on the
            // function, so this is created once — and `shell::events()`
            // borrows its receiver rather than owning it, so a recreation
            // would not lose the queue either.
            Subscription::run(winit_fuchsia_runtime::shell::events).map(Message::Shell),
            // F0: the applet layout, from the configuration.
            Subscription::run(settings::events).map(Message::AppletLayout),
            // F3: a power-button press while the session is active.
            Subscription::run(power_button::presses).map(|()| Message::PowerButton),
            // A8 phase 3: the window manager dismisses a popup (an outside
            // press, Escape, the parent losing focus) by injecting an ordinary
            // `CloseRequested`. Observing it is how the panel learns its menu
            // is gone; without this the button would refuse to reopen it.
            cosmic::iced::event::listen_with(|event, _, id| match event {
                cosmic::iced::Event::Window(cosmic::iced::window::Event::Closed) => {
                    Some(Message::MenuClosed(id))
                }
                cosmic::iced::Event::Window(cosmic::iced::window::Event::CloseRequested) => {
                    Some(Message::MenuClosed(id))
                }
                cosmic::iced::Event::Window(cosmic::iced::window::Event::Resized(size)) => {
                    Some(Message::Resized(id, size))
                }
                // F6: the hover, from every pointer event, captured or not.
                cosmic::iced::Event::Mouse(cosmic::iced::mouse::Event::CursorMoved {
                    position,
                }) => Some(Message::WsPointer(id, Some(position))),
                cosmic::iced::Event::Mouse(cosmic::iced::mouse::Event::CursorLeft) => {
                    Some(Message::WsPointer(id, None))
                }
                _ => None,
            }),
        ])
    }

    fn view(&self) -> Element<'_, Message> {
        // The three groups are laid out with `Fill` spacers between them, so
        // the clock is centred on the *panel* rather than on whatever the
        // start group happens to measure.
        let start = row![self.system_menu(), self.workspaces(), self.zone(applets::Zone::Start)]
            .spacing(EDGE_PADDING)
            .height(Length::Fill)
            .align_y(Alignment::Center);

        container(
            row![
                start,
                cosmic::widget::space::horizontal().width(Length::Fill),
                self.zone(applets::Zone::Center),
                cosmic::widget::space::horizontal().width(Length::Fill),
                // F8: installed applets no setting places come first, then
                // the keyboard layout, then the end zone (the bell last).
                {
                    let mut right =
                        row::with_capacity(4).spacing(APPLET_SPACING).align_y(Alignment::Center);
                    // SEC3 §7: what does not fit, behind `<<`, first.
                    if !self.overflow.is_empty() {
                        right = right.push(self.overflow_button());
                    }
                    if !self.applet_layout.leading.is_empty() {
                        right = right.push(self.slots_of(&self.applet_layout.leading));
                    }
                    right.push(self.layout()).push(self.zone(applets::Zone::End))
                },
            ]
            .height(Length::Fill)
            .align_y(Alignment::Center)
            // The start edge is the system menu's.
            .padding(cosmic::iced::Padding::ZERO.right(EDGE_PADDING)),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .center_y(Length::Fill)
        // Transparent: the window manager paints the background (see the
        // module doc). `Container::Transparent` rather than no class at all,
        // because libcosmic's default container style is not transparent.
        .class(cosmic::style::Container::Transparent)
        .into()
    }
}

#[fuchsia::main(logging_tags = ["camellia", "camellia_panel"])]
async fn main() -> Result<(), anyhow::Error> {
    log::info!("camellia_panel starting");
    // A8 phase 4a: a panel is a shell surface, not a window — no focus, no
    // window state, no close negotiation, and therefore none of the pumps that
    // ask about them.
    winit_fuchsia_runtime::bootstrap_as(winit_fuchsia_runtime::shell::SurfaceRole::ShellSurface)
        .await?;
    // Size is the window manager's: it hands the panel its viewport from the
    // `[[shell_surface]]` block. The value here is only what winit is told
    // before the first `GetLayout` reply arrives.
    // The window manager sizes a shell surface (E1: the display's width, and
    // the config's height), and bootstrap has already been told what it is.
    // `Settings.size` is not optional, so this is that size rather than a
    // guess -- the old `1920` was never what sized the panel, and would have
    // laid out one frame wrong on any other display.
    let (width, height) =
        winit_fuchsia_runtime::initial_logical_size().unwrap_or((1920.0, PANEL_HEIGHT));
    let settings =
        Settings::default().resizable(Some(0.0)).size(cosmic::iced::Size::new(width, height));
    cosmic::app::run::<Panel>(settings, ())?;
    Ok(())
}
