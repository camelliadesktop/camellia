// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! `camellia_dock` (ROADMAP E3) -- the dock: a content-sized pill on the
//! bottom, left or right edge holding a launcher button, the favourite
//! applications and every running one.
//!
//! An ordinary libcosmic application and a shell surface, like the panel
//! (E2): the window manager launches it from the `dock` section of the
//! configuration, places it, and slides it away when a window needs the
//! space. The dock never learns it is hidden. What it owns (design SS2):
//!
//! * **What is in it** -- `model.rs`, from the `apps` registry, the
//!   favourites and E0's `WatchWindows`.
//! * **How it looks** -- the pill it paints itself (a filled rect cannot be
//!   rounded, so the surface's WM background is empty), the icons, the
//!   running dots, the hover label and the context menu (both popups, so
//!   they escape the pill), and the in-surface motion in `motion.rs`.
//! * **What a click means** -- `model::click` and `model::menu`, sent as
//!   E0 verbs through the runtime's worker bridge.
//!
//! Its size is its own: `shell::set_shell_size` reports the pill's content
//! size and the window manager centres a surface of exactly that size on
//! the edge, so the surface *is* the pill and clicks beside it fall through.

camellia_l10n::catalogue!();

mod model;
mod motion;
mod settings;

use std::sync::OnceLock;
use std::time::{Duration, Instant};

use cosmic::app::{Core, Settings, Task};
use cosmic::iced::{Alignment, Length, Subscription, window};
use cosmic::widget::{button, container, icon, mouse_area, text};
use cosmic::{Application, Element};

use model::{ClickAction, Item, MenuRow, Model};
use motion::{ItemMotion, Millis};
use settings::{DockSettings, Position};
use winit_fuchsia_runtime::shell::{Request, ShellEvent, request};

/// Geometry, in logical pixels. The icon size comes from the config.
const PILL_PADDING: f32 = 8.0;
/// Around the icon, inside its slot.
const ITEM_PAD: f32 = 6.0;
/// Between slots. Folded into each slot's length, so a slot sliding open
/// brings its gap with it.
const GAP: f32 = 6.0;
/// The running-indicator band (a row, or a column for a side dock). It is
/// the pill's padding *across* the edge, on both sides, so the icon sits on
/// the pill's centre line and the dots live in the band nearest the screen
/// edge -- the first pass stacked the band under the icon and the icons
/// read as too high.
const DOT_ROW: f32 = 10.0;
const DOT: f32 = 5.0;
const SEPARATOR_LEN: f32 = 13.0;

const HOVER_LABEL_MS: Millis = 300;
const LONG_PRESS_MS: Millis = 500;
const LABEL_H: u32 = 32;
const MENU_W: u32 = 260;
const MENU_ROW_H: u32 = 32;
const MENU_PAD: u32 = 8;
/// A menu taller than this scrolls rather than growing (logical px).
const MAX_MENU_H: f32 = 720.0;

fn label_autosize_id() -> cosmic::iced::core::widget::Id {
    cosmic::iced::core::widget::Id::new("camellia-dock-label-autosize")
}
fn menu_autosize_id() -> cosmic::iced::core::widget::Id {
    cosmic::iced::core::widget::Id::new("camellia-dock-menu-autosize")
}
const FRAME_MS: u64 = 16;

fn now_ms() -> Millis {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as Millis
}

/// One item as the view sees it: the model's item plus its motion, and
/// whether it is on its way out (the model has already dropped it).
struct ViewItem {
    key: String,
    item: Item,
    motion: ItemMotion,
    leaving: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PopupKind {
    /// The hover label over item `usize`.
    Label(usize),
    /// The context menu of item `usize`.
    Menu(usize),
}

struct OpenPopup {
    window: window::Id,
    kind: PopupKind,
}

pub struct Dock {
    core: Core,
    settings: Option<DockSettings>,
    /// E4: the app library -- entries and favourites -- from
    /// `camellia.settings.Library`.
    library: camellia_apps::Library,
    windows: Vec<winit_fuchsia_runtime::shell::WindowSummary>,
    model: Model,
    view_items: Vec<ViewItem>,
    /// The last content size reported to the window manager, logical.
    reported: Option<(f32, f32)>,
    /// A press in progress: which item, when, and whether it has already
    /// become a long press (so the release is not a click).
    pressed: Option<(usize, Millis, bool)>,
    /// The item under the pointer and since when; the label opens after
    /// [`HOVER_LABEL_MS`].
    hover: Option<(usize, Millis)>,
    popup: Option<OpenPopup>,
    /// A popup to open once the current one has closed -- one at a time
    /// (E5's rule: a popup is claimed by adjacency).
    pending_popup: Option<PopupKind>,
}

#[derive(Clone, Debug)]
pub enum Message {
    Shell(ShellEvent),
    Settings(DockSettings),
    Library(camellia_apps::Library),
    Tick(Instant),
    Press(usize),
    Release(usize),
    RightPress(usize),
    Enter(usize),
    Exit(usize),
    /// The pointer left the dock's surface altogether (`CursorLeft`).
    /// `mouse_area` does not report an exit for this case -- iced returns
    /// before comparing hover state when the cursor is unavailable -- so it
    /// is listened for at the window level.
    PointerLeft,
    MenuRow(MenuRow),
    PopupClosed(window::Id),
}

impl Dock {
    fn position(&self) -> Position {
        self.settings.as_ref().map(|s| s.position).unwrap_or_default()
    }

    fn icon_size(&self) -> f32 {
        self.settings.as_ref().map(|s| s.icon_size).unwrap_or(48) as f32
    }

    /// A slot's resting length along the edge: the icon, its padding, and
    /// the gap to the next slot.
    fn slot_len(&self) -> f32 {
        self.icon_size() + 2.0 * ITEM_PAD + GAP
    }

    /// The pill's depth across the edge.
    fn depth(&self) -> f32 {
        self.icon_size() + 2.0 * ITEM_PAD + 2.0 * DOT_ROW
    }

    /// The pill's length along the edge, at rest -- what is reported.
    fn rest_length(&self) -> f32 {
        let n = self.model.items.len() as f32;
        let sep = if self.model.separator_after.is_some() { SEPARATOR_LEN } else { 0.0 };
        PILL_PADDING + n * self.slot_len() - GAP + sep + PILL_PADDING
    }

    /// The index in `view_items` after which the separator is drawn.
    fn separator_view_index(&self) -> Option<usize> {
        let after = self.model.separator_after?;
        // The separator follows the last pinned item; find it in the view
        // list, which may carry leaving items in between.
        let key = self.model.items.get(after)?.app_id().unwrap_or_else(|| "launcher".into());
        self.view_items.iter().position(|v| v.key == key)
    }

    /// Where item `i` sits along the edge, and how long it is, at `now`.
    fn item_span(&self, i: usize, now: Millis) -> (f32, f32) {
        let mut offset = PILL_PADDING;
        let sep = self.separator_view_index();
        for (j, v) in self.view_items.iter().enumerate() {
            if j == i {
                return (offset, v.motion.length_at(now) - GAP);
            }
            offset += v.motion.length_at(now);
            if sep == Some(j) {
                offset += SEPARATOR_LEN;
            }
        }
        (offset, 0.0)
    }

    /// Re-derive the model from what is known and reconcile the view list
    /// against it: kept items keep their motion, new ones slide open,
    /// dropped ones slide shut and are removed when they land.
    fn rebuild(&mut self, now: Millis) {
        if self.settings.is_none() {
            return;
        }
        self.model = model::derive(
            &self.library.apps,
            &self.library.favorites,
            &self.windows,
            &self.model,
            now,
        );
        let slot = self.slot_len();
        let mut next: Vec<ViewItem> = Vec::with_capacity(self.model.items.len() + 2);
        let old = std::mem::take(&mut self.view_items);
        let key_of = |item: &Item| item.app_id().unwrap_or_else(|| "launcher".into());
        let mut old: Vec<Option<ViewItem>> = old.into_iter().map(Some).collect();
        for item in &self.model.items {
            let key = key_of(item);
            let found =
                old.iter_mut().find(|o| o.as_ref().is_some_and(|v| v.key == key && !v.leaving));
            match found.and_then(Option::take) {
                Some(mut v) => {
                    v.item = item.clone();
                    v.motion.rest_length = slot;
                    next.push(v);
                }
                None => next.push(ViewItem {
                    key,
                    item: item.clone(),
                    motion: if old.is_empty() {
                        // The first population: no slide, the pill is new.
                        ItemMotion::resting(slot)
                    } else {
                        ItemMotion::arriving(slot, now)
                    },
                    leaving: false,
                }),
            }
        }
        // Whatever is left in `old` is leaving (or already was). Keep each
        // right after the item that preceded it, so the gap closes in place.
        let old_order: Vec<String> = old.iter().flatten().map(|v| v.key.clone()).collect();
        for v in old.into_iter().flatten() {
            let mut v = v;
            if !v.leaving {
                v.leaving = true;
                v.motion.leaving(now);
            }
            if v.motion.departed(now) {
                continue;
            }
            let predecessor = old_order.iter().take_while(|k| **k != v.key).last().cloned();
            let at = predecessor
                .and_then(|p| next.iter().position(|n| n.key == p).map(|i| i + 1))
                .unwrap_or(0);
            next.insert(at.min(next.len()), v);
        }
        self.view_items = next;
        publish_items(&self.model.items);
        self.report_size();
        // Drops on the shell: which app each icon's drop target stands for.
        winit_fuchsia_runtime::dnd::set_drop_apps(
            self.view_items
                .iter()
                .filter_map(|v| v.item.app_id())
                .map(|app| (u128::from(drop_id(&app)), app)),
        );
    }

    /// Tell the window manager the pill's resting size, when it changed.
    fn report_size(&mut self) {
        if self.settings.is_none() {
            return;
        }
        let (len, depth) = (self.rest_length(), self.depth());
        let size = if self.position().is_horizontal() { (len, depth) } else { (depth, len) };
        if self.reported == Some(size) {
            return;
        }
        match winit_fuchsia_runtime::shell::set_shell_size(size.0, size.1) {
            Ok(()) => self.reported = Some(size),
            Err(e) => log::warn!("E3: could not report the dock's size: {e}"),
        }
    }

    /// Whether the frame subscription must run.
    fn animating(&self, now: Millis) -> bool {
        self.pressed.is_some()
            || self.hover.is_some_and(|_| self.popup.is_none())
            || self.view_items.iter().any(|v| {
                v.motion.scale.is_some()
                    || v.motion.length.is_some()
                    || v.item.launching_since.is_some()
                    || v.item.attention()
            })
            || self.view_items.iter().any(|v| v.leaving && !v.motion.departed(now))
    }

    /// Open a popup the way a libcosmic application does (E4 §15): pick a
    /// `window::Id`, describe the placement, `get_popup`, render it in
    /// `view_window(id)`, and `destroy_popup(id)` when done.
    fn open_popup(&mut self, kind: PopupKind) -> Task<Message> {
        if self.popup.is_some() {
            // One at a time: close what is open and remember what was asked.
            self.pending_popup = Some(kind);
            return self.close_popup();
        }
        let Some(parent) = self.core.main_window_id() else { return Task::none() };
        let Some(positioner) = self.popup_positioner(kind) else { return Task::none() };
        let id = window::Id::unique();
        self.popup = Some(OpenPopup { window: id, kind });
        winit_fuchsia_runtime::popup::get_popup(winit_fuchsia_runtime::popup::PopupSettings::new(
            parent, id, positioner,
        ))
    }

    /// Where a popup of `kind` goes and the size it opens at -- the
    /// arithmetic is the opening size only; `autosize` in the popup's view
    /// corrects it (E4 §14).
    fn popup_positioner(
        &self,
        kind: PopupKind,
    ) -> Option<winit_fuchsia_runtime::popup::Positioner> {
        use winit_fuchsia_runtime::popup::{Anchor, Gravity, Positioner};
        let now = now_ms();
        let index = match kind {
            PopupKind::Label(i) | PopupKind::Menu(i) => i,
        };
        let v = self.view_items.get(index)?;
        let (offset, len) = self.item_span(index, now);
        let (w, h) = match kind {
            PopupKind::Label(_) => {
                let chars = v.item.name().chars().count() as u32;
                ((chars * 8 + 28).clamp(64, 360), LABEL_H)
            }
            PopupKind::Menu(_) => {
                // Arithmetic, not measured (the panel's `menu::height`
                // reasoning): every button row is `MENU_ROW_H`, a divider
                // is one pixel, the column has no spacing.
                let rows = model::menu(&v.item).unwrap_or_default();
                let content: u32 = rows
                    .iter()
                    .map(|r| if matches!(r, MenuRow::Divider) { 1 } else { MENU_ROW_H })
                    .sum();
                (MENU_W, content.max(MENU_ROW_H) + 2 * MENU_PAD)
            }
        };
        let depth = self.depth().round() as u32;
        let (off, len) = (offset.round().max(0.0) as u32, len.round().max(1.0) as u32);
        let gap = winit_fuchsia_runtime::popup::bar_menu_gap();
        let positioner = match self.position() {
            Position::Bottom => Positioner {
                anchor_x: off,
                anchor_y: 0,
                anchor_width: len,
                anchor_height: depth,
                width: w,
                height: h,
                anchor: Anchor::Top,
                gravity: Gravity::Top,
                offset_x: 0,
                offset_y: -gap,
                sticky: false,
            },
            Position::Left => Positioner {
                anchor_x: 0,
                anchor_y: off,
                anchor_width: depth,
                anchor_height: len,
                width: w,
                height: h,
                anchor: Anchor::Right,
                gravity: Gravity::Right,
                offset_x: gap,
                offset_y: 0,
                sticky: false,
            },
            Position::Right => Positioner {
                anchor_x: 0,
                anchor_y: off,
                anchor_width: depth,
                anchor_height: len,
                width: w,
                height: h,
                anchor: Anchor::Left,
                gravity: Gravity::Left,
                offset_x: -gap,
                offset_y: 0,
                sticky: false,
            },
        };
        Some(positioner)
    }

    fn close_popup(&mut self) -> Task<Message> {
        match self.popup.as_ref() {
            Some(p) => winit_fuchsia_runtime::popup::destroy_popup(p.window),
            None => Task::none(),
        }
    }

    fn act(&mut self, action: ClickAction, index: usize, now: Millis) {
        match action {
            ClickAction::Launch(id) => {
                log::info!("E3: launching {id}");
                if let Err(e) = request(Request::Launch { id }) {
                    log::warn!("E3: launch request failed: {e}");
                    return;
                }
                if let Some(v) = self.view_items.get_mut(index) {
                    v.item.launching_since = Some(now);
                }
                // The model must remember it too, or the next snapshot
                // rebuild forgets the pulse.
                if let Some(item) = self.model.items.get_mut(index) {
                    item.launching_since = Some(now);
                }
            }
            ClickAction::Activate(id) => {
                if let Err(e) = request(Request::Activate { id }) {
                    log::warn!("E3: activate request failed: {e}");
                }
            }
            ClickAction::OpenSettings => {
                if let Err(e) = request(Request::OpenSettings) {
                    log::warn!("E3: OpenSettings request failed: {e}");
                }
            }
            ClickAction::OpenStore => {
                if let Err(e) = request(Request::OpenStore) {
                    log::warn!("P5: OpenStore request failed: {e}");
                }
            }
            ClickAction::OpenMonitor => {
                if let Err(e) = request(Request::OpenMonitor) {
                    log::warn!("M1: OpenMonitor request failed: {e}");
                }
            }
            // E4: the first button toggles the launcher.
            ClickAction::OpenLauncher => {
                if let Err(e) = request(Request::ToggleShellSurface { name: "launcher".into() }) {
                    log::warn!("E4: could not toggle the launcher: {e}");
                }
            }
            ClickAction::Nothing => {}
        }
    }

    // --- view ---------------------------------------------------------------

    fn slot(&self, i: usize, v: &ViewItem, now: Millis) -> Element<'_, Message> {
        let horizontal = self.position().is_horizontal();
        let icon_size = self.icon_size();
        let inner = icon_size + 2.0 * ITEM_PAD;
        let scale = v.motion.scale_at(now, v.item.launching_since);
        let px = (icon_size * scale).round().max(1.0) as u16;
        let glyph = match (v.item.icon_file(), v.item.icon()) {
            // P1: the app's own icon, from its package (via the store).
            (Some(path), _) => icon::from_path(path).icon().size(px),
            (None, Some(name)) => icon::from_name(name).size(px).icon(),
            (None, None) => icon::from_name("application-x-executable").size(px).icon(),
        };
        let picture = container(glyph)
            .width(Length::Fixed(inner))
            .height(Length::Fixed(inner))
            .align_x(Alignment::Center)
            .align_y(Alignment::Center);
        let dots = self.dots(&v.item, now);
        // The band opposite the dots is empty, so the icon is centred.
        let balance = || {
            cosmic::iced::widget::Space::new()
                .width(Length::Fixed(if horizontal { 1.0 } else { DOT_ROW }))
                .height(Length::Fixed(if horizontal { DOT_ROW } else { 1.0 }))
        };
        let content: Element<'_, Message> = if horizontal {
            cosmic::widget::column::with_capacity(3)
                .push(balance())
                .push(picture)
                .push(dots)
                .align_x(Alignment::Center)
                .into()
        } else {
            // A side dock puts the dots on the screen-edge side.
            let mut r = cosmic::widget::row::with_capacity(3);
            if self.position() == Position::Left {
                r = r.push(dots).push(picture).push(balance());
            } else {
                r = r.push(balance()).push(picture).push(dots);
            }
            r.align_y(Alignment::Center).into()
        };
        let area: Element<'_, Message> = mouse_area(content)
            .on_press(Message::Press(i))
            .on_release(Message::Release(i))
            .on_right_press(Message::RightPress(i))
            .on_enter(Message::Enter(i))
            .on_exit(Message::Exit(i))
            .into();
        // Drops on the shell: an app's icon takes dragged files, which open
        // in the app (the window manager and Files do the opening). A drag
        // over it lights it as hovering does.
        let area: Element<'_, Message> = match v.item.app_id() {
            Some(app) => cosmic::widget::DndDestination::new(
                area,
                vec![std::borrow::Cow::Borrowed("text/uri-list")],
            )
            .drag_id(drop_id(&app))
            .action(cosmic::iced::clipboard::dnd::DndAction::Copy)
            .preferred_action(cosmic::iced::clipboard::dnd::DndAction::Copy)
            .on_enter(move |_, _, _| Message::Enter(i))
            .on_leave(move || Message::Exit(i))
            .into(),
            None => area,
        };
        // The slot's length is what slides; the icon stays centred in it and
        // is clipped as it closes.
        let len = (v.motion.length_at(now) - GAP).max(0.0);
        let cell = container(area).align_x(Alignment::Center).align_y(Alignment::Center).clip(true);
        let cell = if horizontal {
            cell.width(Length::Fixed(len)).height(Length::Fixed(inner + 2.0 * DOT_ROW))
        } else {
            cell.width(Length::Fixed(inner + 2.0 * DOT_ROW)).height(Length::Fixed(len))
        };
        // And the gap, as the slot's own margin, so it slides with it.
        let gap = (v.motion.length_at(now) - len).max(0.0);
        let spacer = if horizontal {
            cosmic::iced::widget::Space::new().width(Length::Fixed(gap)).height(Length::Fixed(1.0))
        } else {
            cosmic::iced::widget::Space::new().width(Length::Fixed(1.0)).height(Length::Fixed(gap))
        };
        if horizontal {
            cosmic::widget::row::with_capacity(2).push(cell).push(spacer).into()
        } else {
            cosmic::widget::column::with_capacity(2).push(cell).push(spacer).into()
        }
    }

    /// The running indicators: one dot per window, up to three; the
    /// focused application's dot in the accent colour, an attention dot
    /// pulsing.
    fn dots(&self, item: &Item, now: Millis) -> Element<'_, Message> {
        let horizontal = self.position().is_horizontal();
        let n = item.windows.len().min(3);
        let focused = item.focused();
        let attention = item.attention();
        let mut dots: Vec<Element<'_, Message>> = Vec::with_capacity(n);
        for _ in 0..n {
            let alpha = if attention {
                0.35 + 0.65 * (0.5 - 0.5 * (now as f32 / 300.0).cos())
            } else if focused {
                1.0
            } else {
                0.55
            };
            let use_accent = focused || attention;
            dots.push(
                container(
                    cosmic::iced::widget::Space::new()
                        .width(Length::Fixed(DOT))
                        .height(Length::Fixed(DOT)),
                )
                .class(cosmic::style::Container::custom(move |theme| {
                    let cosmic = theme.cosmic();
                    let mut c = if use_accent {
                        cosmic::iced::Color::from(cosmic.accent_color())
                    } else {
                        cosmic::iced::Color::from(cosmic.on_bg_color())
                    };
                    c.a = alpha;
                    cosmic::iced::widget::container::Style {
                        background: Some(cosmic::iced::Background::Color(c)),
                        border: cosmic::iced::Border {
                            radius: (DOT / 2.0).into(),
                            width: 0.0,
                            color: cosmic::iced::Color::TRANSPARENT,
                        },
                        ..Default::default()
                    }
                }))
                .into(),
            );
        }
        let strip: Element<'_, Message> = if horizontal {
            cosmic::widget::row::with_children(dots).spacing(3).align_y(Alignment::Center).into()
        } else {
            cosmic::widget::column::with_children(dots).spacing(3).align_x(Alignment::Center).into()
        };
        let holder = container(strip).align_x(Alignment::Center).align_y(Alignment::Center);
        if horizontal {
            holder.width(Length::Shrink).height(Length::Fixed(DOT_ROW)).into()
        } else {
            holder.width(Length::Fixed(DOT_ROW)).height(Length::Shrink).into()
        }
    }

    fn separator(&self) -> Element<'_, Message> {
        let horizontal = self.position().is_horizontal();
        let inner = self.icon_size() + 2.0 * ITEM_PAD;
        let line =
            container(cosmic::iced::widget::Space::new().width(Length::Fill).height(Length::Fill))
                .class(cosmic::style::Container::custom(|theme| {
                    let cosmic = theme.cosmic();
                    let surface = cosmic.background(theme.transparent);
                    cosmic::iced::widget::container::Style {
                        background: Some(cosmic::iced::Background::Color(
                            cosmic::iced::Color::from(surface.divider),
                        )),
                        ..Default::default()
                    }
                }));
        let (w, h) = if horizontal { (1.0, inner * 0.6) } else { (inner * 0.6, 1.0) };
        let line = line.width(Length::Fixed(w)).height(Length::Fixed(h));
        let cell = container(line).align_x(Alignment::Center).align_y(Alignment::Center);
        if horizontal {
            cell.width(Length::Fixed(SEPARATOR_LEN))
                .height(Length::Fixed(inner + 2.0 * DOT_ROW))
                .into()
        } else {
            cell.width(Length::Fixed(inner + 2.0 * DOT_ROW))
                .height(Length::Fixed(SEPARATOR_LEN))
                .into()
        }
    }

    fn view_label(&self, index: usize) -> Element<'_, Message> {
        let name = self.view_items.get(index).map(|v| v.item.name()).unwrap_or_default();
        // Autosized (E4 §14): the label's window takes the size of this
        // container, so the width estimate the popup opened with is only
        // that -- a CJK name or a long one ends up exactly as wide as its
        // text. Both axes auto, with the opening size as the floor so it
        // never shrinks below a readable pill.
        // C22: styled as every other popup (the menu, notifications, the
        // launcher): the theme surface, its divider and `radius_m`, under the
        // WM's `popup.opacity`. It wore the pill's style, whose transparency
        // read over a light desktop as a grey outline round nothing.
        let pill = container(text::body(name))
            .padding([6, 12])
            .align_x(Alignment::Center)
            .align_y(Alignment::Center)
            .class(popup_surface());
        cosmic::widget::autosize::autosize(pill, label_autosize_id())
            .min_width(48.0)
            .min_height(LABEL_H as f32)
            .into()
    }

    fn view_menu(&self, index: usize) -> Element<'_, Message> {
        let rows =
            self.view_items.get(index).and_then(|v| model::menu(&v.item)).unwrap_or_default();
        let mut col = cosmic::widget::column::with_capacity(rows.len()).spacing(0);
        for r in rows {
            match &r {
                MenuRow::Divider => col = col.push(cosmic::widget::divider::horizontal::light()),
                _ => {
                    let enabled = match &r {
                        MenuRow::Pin { enabled } | MenuRow::Unpin { enabled } => *enabled,
                        _ => true,
                    };
                    let label = r.label();
                    let mut content = cosmic::widget::row::with_capacity(2)
                        .push(text::body(label).width(Length::Fill))
                        .align_y(Alignment::Center);
                    if let MenuRow::Window { focused: true, .. } = &r {
                        content = content.push(icon::from_name("object-select-symbolic").size(16));
                    }
                    let b = button::custom(content)
                        .width(Length::Fill)
                        .height(Length::Fixed(MENU_ROW_H as f32))
                        .class(cosmic::theme::Button::AppletMenu);
                    let b = if enabled { b.on_press(Message::MenuRow(r.clone())) } else { b };
                    col = col.push(b);
                }
            }
        }
        // Autosized in height, at the popup's width: the rows are what they
        // are, and the arithmetic in `open_popup_with` is only the size the
        // popup opens at.
        let surface =
            container(col).padding(MENU_PAD as u16).width(Length::Fill).class(popup_surface());
        cosmic::widget::autosize::autosize(surface, menu_autosize_id())
            .auto_width(false)
            .max_height(MAX_MENU_H)
            .into()
    }
}

/// Transcribed from libcosmic's `applet::popup_container` (as the panel's
/// and the clock's menus are): the surface colour, its `on` for text, a
/// one-pixel divider border, and `radius_m` -- the radius the window manager
/// cuts a popup's shadow at.
fn popup_surface() -> cosmic::style::Container<'static> {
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

/// The pill. Fill, border and radius come from the `dock` settings
/// (`background`, `border`, `radius`); a missing fill is fully transparent
/// and a missing border is the theme's divider colour. A radius rather than
/// the theme's `radius_xl`, by request: a full pill read as too round, and
/// macOS's dock is a rounded rectangle.
fn pill_surface(settings: Option<&DockSettings>) -> cosmic::style::Container<'static> {
    let radius = settings.map(|s| s.radius as f32).unwrap_or(20.0);
    dock_surface(settings, radius)
}

fn dock_surface(settings: Option<&DockSettings>, radius: f32) -> cosmic::style::Container<'static> {
    let (fill, opacity, border) = match settings {
        Some(s) => (s.background, s.opacity, s.border),
        None => (None, 0.0, None),
    };
    cosmic::style::Container::custom(move |theme| {
        let cosmic = theme.cosmic();
        let surface = cosmic.background(theme.transparent);
        let colour = |c: [f32; 4]| cosmic::iced::Color::from_rgba(c[0], c[1], c[2], c[3]);
        // The fill colour (`dock.background`, else the theme's surface) at
        // `dock.opacity`: the transparency setting, separate from the panel's.
        let mut bg = fill.map(colour).unwrap_or_else(|| cosmic::iced::Color::from(surface.base));
        bg.a = opacity;
        let border = border.map(colour).unwrap_or_else(|| {
            let mut b = cosmic::iced::Color::from(surface.divider);
            b.a = b.a.max(0.6);
            b
        });
        cosmic::iced::widget::container::Style {
            icon_color: Some(cosmic::iced::Color::from(surface.on)),
            text_color: Some(cosmic::iced::Color::from(surface.on)),
            background: Some(cosmic::iced::Background::Color(bg)),
            border: cosmic::iced::Border { radius: radius.into(), width: 1.0, color: border },
            shadow: Default::default(),
            snap: true,
        }
    })
}

impl Application for Dock {
    type Executor = cosmic::executor::Default;
    type Flags = ();
    type Message = Message;
    const APP_ID: &'static str = "org.camelliadesktop.Dock";

    fn core(&self) -> &Core {
        &self.core
    }

    fn core_mut(&mut self) -> &mut Core {
        &mut self.core
    }

    fn init(mut core: Core, _flags: ()) -> (Self, Task<Message>) {
        // A shell client sets `cosmic::applet::run`'s flag block itself
        // (E2 SS9): no header bar, no content container, no padding.
        core.window.show_headerbar = false;
        core.window.content_container = false;
        core.window.sharp_corners = true;
        core.window.show_maximize = false;
        core.window.show_minimize = false;
        core.window.show_close = false;
        core.window.use_template = false;
        core.window.border_padding = Some(0);
        settings::start();
        camellia_apps::watch::start("E3");
        (
            Dock {
                core,
                settings: None,
                library: camellia_apps::Library::default(),
                windows: Vec::new(),
                model: Model::default(),
                view_items: Vec::new(),
                reported: None,
                pressed: None,
                hover: None,
                popup: None,
                pending_popup: None,
            },
            Task::future(async {
                if let Err(e) = request(Request::WatchWindows) {
                    log::warn!("E3: could not start the window watch: {e}");
                }
                cosmic::Action::None
            }),
        )
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        let now = now_ms();
        match message {
            Message::Shell(ShellEvent::Windows(windows)) => {
                self.windows = windows;
                self.rebuild(now);
            }
            Message::Shell(_) => {}
            Message::Library(lib) => {
                self.library = lib;
                // P1: an app's own icon where it is on disk.
                self.library.resolve_icons();
                self.rebuild(now);
            }
            Message::Settings(s) => {
                let orientation_changed =
                    self.settings.as_ref().is_some_and(|old| old.position != s.position);
                self.settings = Some(s);
                if orientation_changed {
                    // D8: a position change snaps.
                    self.view_items.clear();
                    self.reported = None;
                }
                self.rebuild(now);
            }
            Message::Tick(_) => {
                // Settle motion; drop departed items.
                let before = self.view_items.len();
                for v in self.view_items.iter_mut() {
                    v.motion.settle(now);
                }
                self.view_items.retain(|v| !(v.leaving && v.motion.departed(now)));
                if self.view_items.len() != before {
                    self.report_size();
                }
                // A launch pulse that expired.
                if self
                    .model
                    .items
                    .iter()
                    .any(|i| i.launching_since.is_some_and(|s| now - s >= model::LAUNCH_PULSE_MS))
                {
                    self.rebuild(now);
                }
                // Long press.
                if let Some((i, at, false)) = self.pressed {
                    if now - at >= LONG_PRESS_MS {
                        self.pressed = Some((i, at, true));
                        if let Some(v) = self.view_items.get_mut(i) {
                            v.motion.release(now);
                        }
                        if self.view_items.get(i).and_then(|v| model::menu(&v.item)).is_some() {
                            return self.open_popup(PopupKind::Menu(i));
                        }
                    }
                }
                // Hover label.
                if let Some((i, since)) = self.hover {
                    if self.popup.is_none()
                        && self.pending_popup.is_none()
                        && self.pressed.is_none()
                        && now - since >= HOVER_LABEL_MS
                    {
                        return self.open_popup(PopupKind::Label(i));
                    }
                }
            }
            Message::Press(i) => {
                self.pressed = Some((i, now, false));
                // A pressed item does not re-label until it is re-entered.
                self.hover = None;
                if let Some(v) = self.view_items.get_mut(i) {
                    v.motion.press(now);
                }
                // A press dismisses the label; the menu is the WM's to
                // dismiss (an outside press) and this press is inside the
                // dock, so close it too.
                if self.popup.is_some() {
                    return self.close_popup();
                }
            }
            Message::Release(i) => {
                if let Some(v) = self.view_items.get_mut(i) {
                    v.motion.release(now);
                }
                let Some((pressed, _, long)) = self.pressed.take() else { return Task::none() };
                if long || pressed != i {
                    return Task::none();
                }
                let action = match self.view_items.get(i) {
                    Some(v) if !v.leaving => model::click(&v.item),
                    _ => ClickAction::Nothing,
                };
                self.act(action, i, now);
            }
            Message::RightPress(i) => {
                self.pressed = None;
                if self.view_items.get(i).and_then(|v| model::menu(&v.item)).is_some() {
                    return self.open_popup(PopupKind::Menu(i));
                }
            }
            Message::Enter(i) => {
                log::info!("E3: pointer entered item {i}");
                self.hover = Some((i, now));
                // Moving from one item to another with a label up: re-label.
                if let Some(p) = &self.popup {
                    if matches!(p.kind, PopupKind::Label(j) if j != i) {
                        self.pending_popup = Some(PopupKind::Label(i));
                        return self.close_popup();
                    }
                }
            }
            Message::Exit(i) => {
                if self.hover.is_some_and(|(j, _)| j == i) {
                    self.hover = None;
                }
                if let Some(p) = &self.popup {
                    if p.kind == PopupKind::Label(i) {
                        return self.close_popup();
                    }
                }
            }
            Message::MenuRow(row) => {
                match row {
                    MenuRow::Window { id, .. } => {
                        if let Err(e) = request(Request::Activate { id }) {
                            log::warn!("E3: activate request failed: {e}");
                        }
                    }
                    MenuRow::MinimizeAll(ids) => {
                        for id in ids {
                            let _ = request(Request::Minimize { id });
                        }
                    }
                    MenuRow::CloseAll(ids) => {
                        for id in ids {
                            let _ = request(Request::CloseWindow { id });
                        }
                    }
                    MenuRow::Divider | MenuRow::Pin { .. } | MenuRow::Unpin { .. } => {}
                }
                return self.close_popup();
            }
            Message::PointerLeft => {
                log::info!("E3: pointer left the dock");
                self.hover = None;
                self.pressed = None;
                if self.popup.as_ref().is_some_and(|p| matches!(p.kind, PopupKind::Label(_))) {
                    return self.close_popup();
                }
            }
            Message::PopupClosed(id) => {
                if self.popup.as_ref().is_some_and(|p| p.window == id) {
                    // A label that closed -- for whatever reason: the pointer
                    // left, a press here, an outside press the window manager
                    // dismissed it for -- must not come straight back. The
                    // first pass re-opened it from a stale `hover` every
                    // tick, which read as a label fading in and out forever
                    // and, because an open popup pins the dock shown, kept
                    // `dodge` from ever hiding it.
                    if matches!(self.popup.as_ref().map(|p| p.kind), Some(PopupKind::Label(_))) {
                        self.hover = None;
                    }
                    self.popup = None;
                    if let Some(kind) = self.pending_popup.take() {
                        return self.open_popup(kind);
                    }
                }
            }
        }
        Task::none()
    }

    fn view_window(&self, id: window::Id) -> Element<'_, Message> {
        if let Some(p) = &self.popup {
            if p.window == id {
                return match p.kind {
                    PopupKind::Label(i) => self.view_label(i),
                    PopupKind::Menu(i) => self.view_menu(i),
                };
            }
        }
        self.view()
    }

    fn subscription(&self) -> Subscription<Message> {
        let now = now_ms();
        let mut subs = vec![
            Subscription::run(winit_fuchsia_runtime::shell::events).map(Message::Shell),
            Subscription::run(settings::events).map(Message::Settings),
            Subscription::run(camellia_apps::watch::events).map(Message::Library),
            cosmic::iced::event::listen_with(|event, _, id| match event {
                cosmic::iced::Event::Window(cosmic::iced::window::Event::Closed)
                | cosmic::iced::Event::Window(cosmic::iced::window::Event::CloseRequested) => {
                    Some(Message::PopupClosed(id))
                }
                cosmic::iced::Event::Mouse(cosmic::iced::mouse::Event::CursorLeft) => {
                    Some(Message::PointerLeft)
                }
                _ => None,
            }),
        ];
        // The frame clock runs only while something moves or a timer is
        // pending, so an idle dock presents nothing (E2 SS10.1's lesson).
        if self.animating(now) {
            subs.push(
                cosmic::iced::time::every(Duration::from_millis(FRAME_MS)).map(Message::Tick),
            );
        }
        Subscription::batch(subs)
    }

    fn view(&self) -> Element<'_, Message> {
        let now = now_ms();
        let horizontal = self.position().is_horizontal();
        let sep = self.separator_view_index();
        let mut cells: Vec<Element<'_, Message>> = Vec::with_capacity(self.view_items.len() + 1);
        for (i, v) in self.view_items.iter().enumerate() {
            cells.push(self.slot(i, v, now));
            if sep == Some(i) {
                cells.push(self.separator());
            }
        }
        let strip: Element<'_, Message> = if horizontal {
            cosmic::widget::row::with_children(cells).align_y(Alignment::Center).into()
        } else {
            cosmic::widget::column::with_children(cells).align_x(Alignment::Center).into()
        };
        container(strip)
            // Padding along the edge only: across it, the dot bands are the
            // padding.
            .padding(if horizontal { [0, PILL_PADDING as u16] } else { [PILL_PADDING as u16, 0] })
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Alignment::Center)
            .align_y(Alignment::Center)
            .class(pill_surface(self.settings.as_ref()))
            .into()
    }
}

#[fuchsia::main(logging_tags = ["camellia", "camellia_dock"])]
async fn main() -> Result<(), anyhow::Error> {
    log::info!("camellia_dock starting");
    winit_fuchsia_runtime::bootstrap_as(winit_fuchsia_runtime::shell::SurfaceRole::ShellSurface)
        .await?;
    // The window manager sizes the surface from what the dock reports; until
    // then it is parked, and this is only what winit is told first.
    let (width, height) = winit_fuchsia_runtime::initial_logical_size().unwrap_or((64.0, 64.0));
    let settings = Settings::default()
        .resizable(Some(0.0))
        .size(cosmic::iced::Size::new(width.max(1.0), height.max(1.0)));
    cosmic::app::run::<Dock>(settings, ())?;
    Ok(())
}

/// `root/dock/items`: how many items the dock shows (the launcher button,
/// favourites and running apps; not those sliding out), so a test can wait
/// for the library to have arrived before it judges the pill (DEBT13).
/// `root/dock/names` (N3): what it calls them, in the reader's language.
fn publish_items(items: &[model::Item]) {
    use fuchsia_inspect::{Property, StringProperty, UintProperty};
    static NODE: std::sync::OnceLock<(UintProperty, StringProperty)> = std::sync::OnceLock::new();
    let (count, names) = NODE.get_or_init(|| {
        let root = fuchsia_inspect::component::inspector().root();
        let node = root.create_child("dock");
        let properties = (node.create_uint("items", 0), node.create_string("names", ""));
        root.record(node);
        properties
    });
    count.set(items.len() as u64);
    names.set(&items.iter().map(|i| i.name()).collect::<Vec<_>>().join(", "));
}

/// Drops on the shell: an icon's drop-target id, stable for its app (so the
/// runtime can name the app under a drag). The top bit keeps it clear of the
/// toolkit's own counter-made ids.
fn drop_id(app_id: &str) -> u64 {
    // FNV-1a.
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in app_id.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h | (1 << 63)
}
