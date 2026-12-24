// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! `camellia_notifications_applet` (E5) -- the panel's notification applet:
//! a bell in the bar, and the toasts as **sticky popups** hanging under it.
//!
//! `camellia_clock_applet` copied, as the roadmap says every applet should
//! be: an ordinary libcosmic application the panel launches into its
//! `applets` collection and embeds as a child viewport. What is new is that
//! this one opens *several* popups at once and keeps them in step with a
//! daemon (`camellia_notifications`, over `Notifications.WatchActive`), which
//! is the single truth for what exists; this process decides only how it is
//! shown (`stack.rs`, pure) and draws it (`card.rs`).
//!
//! **Why toasts are popups** (design §0.1): a popup is already a Flatland
//! view of exactly the card's size, placed and shadowed by the window
//! manager, injected into, faded in and out, and repositionable. The only
//! thing a menu contract lacked was surviving the user's clicks elsewhere,
//! and that is phase 2's `Positioner.sticky`.

camellia_l10n::catalogue!();

mod card;
mod client;
mod history;
mod stack;

use camellia_l10n::fl;
use cosmic::app::{Core, Settings, Task};
use cosmic::iced::{Alignment, Length, Subscription, window};
use cosmic::widget::{button, column, container, icon, mouse_area, row, text, toggler};
use cosmic::{Application, Element};
use stack::{Notice, Shown};

/// The size the applet asks for at start-up, in its own logical pixels. The
/// panel gives it a slot and the real size arrives as a resize.
const APPLET_WIDTH: f32 = 36.0;
const APPLET_HEIGHT: f32 = 36.0;

/// One toast on screen: the daemon's id, the popup the window manager placed,
/// and the iced window drawn into it.
#[derive(Clone, Debug)]
struct Toast {
    id: u32,
    win: window::Id,
    popup_koid: u64,
    slot: usize,
    height: u32,
    /// `window::close` has been issued; the fade is running. Not shown, not
    /// counted, and gone on `PopupClosed`.
    closing: bool,
}

pub struct NotificationsApplet {
    core: Core,
    /// The applet's own surface height, tracked from resizes (the panel sizes
    /// the slot). It is the bottom edge every toast hangs from.
    height: f32,
    /// The applet's own view koid, fetched once from the raw window handle.
    /// Every `CreatePopup` names it as the parent.
    koid: Option<u64>,
    /// The daemon's active set, newest first.
    active: Vec<Notice>,
    do_not_disturb: bool,
    unread: u32,
    toasts: Vec<Toast>,
    /// A `popup::open` + `window::open` pair whose window has not been
    /// created yet. One at a time: the claim is by adjacency (A8 §17.1), so
    /// the next open waits for `Opened` -- and that holds across the two
    /// kinds, since a toast's window could otherwise claim the history's
    /// popup or the reverse.
    opening: Option<Opening>,
    /// Phase 4: the history popup, while it is open.
    history_window: Option<window::Id>,
    /// A bell press that arrived while a toast was opening; served on
    /// `Opened`.
    history_pending: bool,
    /// The daemon's history, newest first.
    history: Vec<history::Entry>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opening {
    Toast(u32),
    History,
}

#[derive(Clone, Debug)]
pub enum Message {
    Client(client::Event),
    /// The applet's own view koid, which only the raw window handle carries.
    Koid(Option<u64>),
    /// The pending toast's window exists; plan again.
    Opened,
    /// A popup went away -- faded out at our request, or dismissed by the
    /// window manager.
    PopupClosed(window::Id),
    Resized(window::Id, f32),
    /// The bell was pressed: toggle the history popup.
    Bell,
    // The history popup (phase 4). Verbs on the daemon, like the card's.
    RemoveEntry(u32),
    ClearHistory,
    SetDoNotDisturb(bool),
    // Card interactions. All fire-and-forget verbs on the daemon: the effect
    // comes back as the next `Active` snapshot, which is what keeps one
    // authority for what is on screen.
    Dismiss(u32),
    Invoke(u32, String),
    Hover(u32, bool),
}

impl NotificationsApplet {
    fn shown(&self) -> Vec<Shown> {
        self.toasts
            .iter()
            .filter(|t| !t.closing)
            .map(|t| Shown { id: t.id, slot: t.slot, height: t.height })
            .collect()
    }

    /// The positioner for a card in `slot` with the given heights above it.
    /// Anchored to the applet's own surface -- it fills its slot in the bar,
    /// so its bounds are the bell -- bottom-right corner, the card's
    /// **top-right** placed there (`Gravity::BottomLeft`: the popup lies left
    /// of and below the anchor point), so the cards' right edges align under
    /// the bell's right edge. `offset_y` stacks them.
    fn positioner(
        &self,
        height: u32,
        heights_above: &[u32],
    ) -> winit_fuchsia_runtime::popup::Positioner {
        use winit_fuchsia_runtime::popup::Positioner;
        Positioner {
            offset_y: winit_fuchsia_runtime::popup::bar_menu_gap()
                + stack::slot_offset(heights_above) as i32,
            sticky: true,
            ..self.under_bell((stack::CARD_WIDTH, height))
        }
    }

    /// A popup of `size` hanging under the bell, right edges aligned:
    /// anchored to the applet's own surface (it fills its slot, so its
    /// bounds are the bell) at the bottom-right corner, the popup's
    /// **top-right** placed there (`Gravity::BottomLeft`: the popup lies
    /// left of and below the anchor point).
    fn under_bell(&self, size: (u32, u32)) -> winit_fuchsia_runtime::popup::Positioner {
        use winit_fuchsia_runtime::popup::{Anchor, Gravity, Positioner};
        Positioner {
            anchor: Anchor::BottomRight,
            gravity: Gravity::BottomLeft,
            offset_y: winit_fuchsia_runtime::popup::bar_menu_gap(),
            ..Positioner::menu_under((0, 0, APPLET_WIDTH as u32, self.height as u32), size)
        }
    }

    /// The applet's own koid, or the task that fetches it (then re-sends
    /// `message`).
    fn koid_or_fetch(&self) -> Result<u64, Task<Message>> {
        if let Some(k) = self.koid {
            return Ok(k);
        }
        let Some(win) = self.core.main_window_id() else { return Err(Task::none()) };
        Err(cosmic::iced::runtime::window::run_with_handle(win, |handle| match handle.as_raw() {
            cosmic::iced::runtime::window::raw_window_handle::RawWindowHandle::Fuchsia(f) => {
                Some(f.view_ref_koid)
            }
            _ => None,
        })
        .map(|k: Option<u64>| cosmic::Action::App(Message::Koid(k))))
    }

    /// Phase 4: open the history popup under the bell. A normal (non-sticky)
    /// popup, exactly the clock's date popup: a press elsewhere closes it.
    fn open_history(&mut self) -> Task<Message> {
        let koid = match self.koid_or_fetch() {
            Ok(k) => k,
            Err(task) => {
                self.history_pending = true;
                return task;
            }
        };
        let p = self.under_bell((history::POPUP_WIDTH, history::POPUP_HEIGHT));
        if let Err(e) = winit_fuchsia_runtime::popup::open(koid, p) {
            log::warn!("E5: CreatePopup for the history failed: {e}");
            return Task::none();
        }
        let (win, spawn) = window::open(window::Settings {
            size: cosmic::iced::Size::new(
                history::POPUP_WIDTH as f32,
                history::POPUP_HEIGHT as f32,
            ),
            // A dismissal closes it in iced too, never leaking it (M1 §10.7);
            // never resizable: no CSD border to turn a click into a resize (T5a).
            exit_on_close_request: true,
            resizable: false,
            decorations: false,
            ..Default::default()
        });
        self.history_window = Some(win);
        self.opening = Some(Opening::History);
        // Opening it is reading it.
        client::mark_history_read();
        spawn.map(|_| cosmic::Action::App(Message::Opened))
    }

    fn history_view(&self) -> Element<'_, Message> {
        let spacing = cosmic::theme::spacing();
        let now = zx::MonotonicInstant::get().into_nanos();
        let formats = camellia_l10n::format::current();

        let header = row![
            text::heading(fl!("notifications")).width(Length::Fill),
            text::caption(fl!("do-not-disturb")),
            toggler(self.do_not_disturb).on_toggle(Message::SetDoNotDisturb),
        ]
        .spacing(spacing.space_xs)
        .align_y(Alignment::Center);

        let mut items = column![].spacing(spacing.space_xxs);
        if self.history.is_empty() {
            items = items.push(
                container(text::body(fl!("none")))
                    .width(Length::Fill)
                    .padding(spacing.space_m)
                    .center_x(Length::Fill),
            );
        }
        for e in &self.history {
            let n = &e.notice;
            let app = if n.app_name.is_empty() { fl!("notification") } else { n.app_name.clone() };
            let mut top = row![].spacing(spacing.space_xs).align_y(Alignment::Center);
            if !n.app_icon.is_empty() {
                top = top.push(icon::from_name(n.app_icon.as_str()).size(16));
            }
            top = top.push(text::caption(app).width(Length::Fill));
            top = top.push(text::caption(formats.moment(history::wall_time(now, e.closed_at))));
            top = top.push(card::close_button(Message::RemoveEntry(n.id)));
            let mut body = column![top, text::body(n.summary.as_str())].spacing(2);
            let line = history::one_line(&n.body, 44);
            if !line.is_empty() {
                body = body.push(text::caption(line));
            }
            // The same row style the panel's menu uses (E2 §14): clear at
            // rest, highlighted on hover, `background.on` for its text.
            items = items.push(
                button::custom(body)
                    .width(Length::Fill)
                    .padding(spacing.space_xs)
                    .class(cosmic::theme::Button::AppletMenu),
            );
        }

        let footer = row![
            cosmic::widget::space::horizontal().width(Length::Fill),
            button::standard(fl!("clear")).on_press(Message::ClearHistory),
        ];

        container(
            column![
                header,
                cosmic::widget::divider::horizontal::light(),
                cosmic::widget::scrollable(items).height(Length::Fill),
                footer,
            ]
            .spacing(spacing.space_xs),
        )
        .padding(spacing.space_s)
        .width(Length::Fill)
        .height(Length::Fill)
        .class(card::popup_surface())
        .into()
    }

    /// Bring the popups into line with the daemon's snapshot: close what is
    /// gone, move what shifted, open the next one.
    fn reconcile(&mut self) -> Task<Message> {
        let active_ids: Vec<u32> = self.active.iter().map(|n| n.id).collect();
        let shown = self.shown();
        let plan = stack::plan(&active_ids, &shown);
        let mut tasks = Vec::new();

        for id in &plan.close {
            if let Some(t) = self.toasts.iter_mut().find(|t| t.id == *id && !t.closing) {
                t.closing = true;
                log::info!("E5: toast {id} leaving");
                // The runtime turns this into `Popup.Dismiss`: the window
                // manager fades the popup and the view is torn down when the
                // fade lands (A8 §22).
                tasks.push(window::close(t.win));
            }
        }

        // Slots after the closes: every survivor whose slot moved is
        // re-placed. One `reposition_all` rather than per-card arithmetic,
        // because an offset depends on every card above it.
        let after = stack::slots_after(&active_ids, &shown);
        if !plan.move_to.is_empty() {
            for (id, slot) in &plan.move_to {
                if let Some(t) = self.toasts.iter_mut().find(|t| t.id == *id) {
                    t.slot = *slot;
                }
            }
            tasks.push(self.reposition_all());
        }

        if let Some(id) = plan.open {
            if self.opening.is_some() {
                return Task::batch(tasks);
            }
            let koid = match self.koid_or_fetch() {
                Ok(k) => k,
                Err(task) => {
                    // First open: learn our own koid, then plan again.
                    tasks.push(task);
                    return Task::batch(tasks);
                }
            };
            let Some(notice) = self.active.iter().find(|n| n.id == id) else {
                return Task::batch(tasks);
            };
            let height = stack::card_height(notice);
            // Its slot: where it lands among the survivors, in active order.
            let slot = active_ids
                .iter()
                .take_while(|a| **a != id)
                .filter(|a| after.iter().any(|s| s.id == **a))
                .count();
            let heights_above: Vec<u32> =
                after.iter().filter(|s| s.slot < slot).map(|s| s.height).collect();
            let p = self.positioner(height, &heights_above);
            // The two adjacent statements A8 §17.1 describes: the very next
            // `window::open` claims this registration.
            let popup_koid = match winit_fuchsia_runtime::popup::open(koid, p) {
                Ok(k) => k,
                Err(e) => {
                    log::warn!("E5: CreatePopup for toast {id} failed: {e}");
                    return Task::batch(tasks);
                }
            };
            let (win, spawn) = window::open(window::Settings {
                size: cosmic::iced::Size::new(stack::CARD_WIDTH as f32, height as f32),
                // A dismissal closes it in iced too, never leaking it (M1 §10.7);
                // never resizable: no CSD border to turn a click into a resize (T5a).
                exit_on_close_request: true,
                resizable: false,
                decorations: false,
                ..Default::default()
            });
            log::info!("E5: toast {id} opening in slot {slot} ({}x{height})", stack::CARD_WIDTH);
            // Survivors below the new card move down by its height.
            for t in self.toasts.iter_mut().filter(|t| !t.closing && t.slot >= slot) {
                t.slot += 1;
            }
            self.toasts.push(Toast { id, win, popup_koid, slot, height, closing: false });
            self.opening = Some(Opening::Toast(id));
            tasks.push(spawn.map(|_| cosmic::Action::App(Message::Opened)));
            // The ones that moved down get their new offsets now that the
            // stack knows the new card.
            tasks.push(self.reposition_all());
        }
        Task::batch(tasks)
    }

    /// Re-place every open toast from its current slot. Cheap (one
    /// `Reposition` each) and the simplest way to keep a stack consistent
    /// after an insert above.
    fn reposition_all(&mut self) -> Task<Message> {
        let mut open: Vec<(usize, u32, u64)> = self
            .toasts
            .iter()
            .filter(|t| !t.closing)
            .map(|t| (t.slot, t.height, t.popup_koid))
            .collect();
        open.sort_by_key(|(slot, _, _)| *slot);
        let mut above: Vec<u32> = Vec::new();
        for (_, height, popup_koid) in open {
            let p = self.positioner(height, &above);
            if let Err(e) = winit_fuchsia_runtime::popup::reposition(popup_koid, p) {
                log::warn!("E5: reposition failed: {e}");
            }
            above.push(height);
        }
        Task::none()
    }

    fn bell(&self) -> Element<'_, Message> {
        let name = if self.do_not_disturb {
            "notification-disabled-symbolic"
        } else if self.unread > 0 {
            "notification-new-symbolic"
        } else {
            "notification-symbolic"
        };
        let mut content =
            row![icon::from_name(name).size(16)].spacing(4).align_y(Alignment::Center);
        if let (Some(badge), false) = (history::badge(self.unread), self.do_not_disturb) {
            content = content.push(text::caption(badge));
        }
        mouse_area(
            container(content)
                .width(Length::Fill)
                .height(Length::Fill)
                .center_x(Length::Fill)
                .center_y(Length::Fill)
                .class(cosmic::style::Container::Transparent),
        )
        .on_press(Message::Bell)
        .into()
    }
}

impl Application for NotificationsApplet {
    type Executor = cosmic::executor::Default;
    type Flags = ();
    type Message = Message;
    const APP_ID: &'static str = "org.camelliadesktop.NotificationsApplet";

    fn core(&self) -> &Core {
        &self.core
    }

    fn core_mut(&mut self) -> &mut Core {
        &mut self.core
    }

    fn init(mut core: Core, _flags: ()) -> (Self, Task<Message>) {
        // E2 §9's flag block: chrome inside chrome.
        core.window.show_headerbar = false;
        core.window.content_container = false;
        core.window.sharp_corners = true;
        core.window.show_maximize = false;
        core.window.show_minimize = false;
        core.window.show_close = false;
        core.window.use_template = false;
        core.window.border_padding = Some(0);
        client::start();
        (
            NotificationsApplet {
                core,
                height: APPLET_HEIGHT,
                koid: None,
                active: Vec::new(),
                do_not_disturb: false,
                unread: 0,
                toasts: Vec::new(),
                opening: None,
                history_window: None,
                history_pending: false,
                history: Vec::new(),
            },
            Task::none(),
        )
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Client(client::Event::Active { notices, do_not_disturb }) => {
                self.active = notices;
                self.do_not_disturb = do_not_disturb;
                return self.reconcile();
            }
            Message::Client(client::Event::History { entries, unread, do_not_disturb }) => {
                self.history = entries;
                self.unread = unread;
                self.do_not_disturb = do_not_disturb;
            }
            Message::Client(client::Event::Lost) => {
                self.active.clear();
                return self.reconcile();
            }
            Message::Koid(Some(k)) => {
                self.koid = Some(k);
                if self.history_pending && self.opening.is_none() {
                    self.history_pending = false;
                    return self.open_history();
                }
                return self.reconcile();
            }
            Message::Koid(None) => {
                log::warn!("E5: the applet's window handle is not a Fuchsia one")
            }
            Message::Opened => {
                match self.opening.take() {
                    // The card's window exists: its expiry counts from now
                    // (§14.8), not from when the sender posted it.
                    Some(Opening::Toast(id)) => client::mark_shown(id),
                    Some(Opening::History) | None => {}
                }
                // A bell press that waited on a toast's open goes first;
                // the toasts plan again after it.
                if self.history_pending {
                    self.history_pending = false;
                    return self.open_history();
                }
                return self.reconcile();
            }
            Message::PopupClosed(win) => {
                if self.history_window == Some(win) {
                    self.history_window = None;
                    if self.opening == Some(Opening::History) {
                        self.opening = None;
                    }
                    return self.reconcile();
                }
                if let Some(i) = self.toasts.iter().position(|t| t.win == win) {
                    let t = self.toasts.remove(i);
                    if !t.closing {
                        log::info!("E5: toast {} was dismissed by the window manager", t.id);
                    }
                    if self.opening == Some(Opening::Toast(t.id)) {
                        self.opening = None;
                    }
                    return self.reconcile();
                }
            }
            Message::Resized(id, height) => {
                if self.core.main_window_id() == Some(id) {
                    self.height = height;
                }
            }
            Message::Bell => {
                // Pressing it again closes it, as every menu button does.
                if let Some(id) = self.history_window.take() {
                    return window::close(id);
                }
                if self.opening.is_some() {
                    // A toast is mid-open; its window must claim its popup
                    // first (adjacency). Served on `Opened`.
                    self.history_pending = true;
                    return Task::none();
                }
                return self.open_history();
            }
            Message::RemoveEntry(id) => client::remove_from_history(id),
            Message::ClearHistory => client::clear_history(),
            Message::SetDoNotDisturb(on) => client::set_do_not_disturb(on),
            Message::Dismiss(id) => client::dismiss(id),
            Message::Invoke(id, key) => client::invoke_action(id, key),
            Message::Hover(id, on) => client::set_hovered(id, on),
        }
        Task::none()
    }

    fn view_window(&self, id: window::Id) -> Element<'_, Message> {
        if self.history_window == Some(id) {
            return self.history_view();
        }
        if let Some(t) = self.toasts.iter().find(|t| t.win == id) {
            if let Some(n) = self.active.iter().find(|n| n.id == t.id) {
                return card::view(n);
            }
            // Closing, and already gone from the snapshot: draw nothing
            // while the fade runs.
            return cosmic::widget::space::horizontal().into();
        }
        self.view()
    }

    fn subscription(&self) -> Subscription<Message> {
        Subscription::batch([
            client::subscription().map(Message::Client),
            cosmic::iced::event::listen_with(|event, _, id| match event {
                cosmic::iced::Event::Window(cosmic::iced::window::Event::Closed)
                | cosmic::iced::Event::Window(cosmic::iced::window::Event::CloseRequested) => {
                    Some(Message::PopupClosed(id))
                }
                cosmic::iced::Event::Window(cosmic::iced::window::Event::Resized(size)) => {
                    Some(Message::Resized(id, size.height))
                }
                _ => None,
            }),
        ])
    }

    fn view(&self) -> Element<'_, Message> {
        self.bell()
    }
}

#[fuchsia::main(logging_tags = ["camellia", "camellia_notifications_applet"])]
async fn main() -> Result<(), anyhow::Error> {
    log::info!("camellia_notifications_applet starting");
    winit_fuchsia_runtime::bootstrap_as(winit_fuchsia_runtime::shell::SurfaceRole::ShellSurface)
        .await?;
    let settings = Settings::default()
        .resizable(Some(0.0))
        .size(cosmic::iced::Size::new(APPLET_WIDTH, APPLET_HEIGHT));
    cosmic::app::run::<NotificationsApplet>(settings, ())?;
    Ok(())
}
