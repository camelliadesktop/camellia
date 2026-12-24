// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! `camellia_display_applet` (F10) -- how the desktop looks and arranges
//! windows: Light, Dark or Auto; tile windows; keep the screen on. An icon
//! whose click opens the popup. The settings service and the window manager
//! own all three (`desktop.rs`). A static child of the panel (F0).
//! See //src/camellia/documentation/f10_display_applet.md.

camellia_l10n::catalogue!();

mod desktop;

use camellia_l10n::fl;
use cosmic::app::{Core, Settings, Task};
use cosmic::iced::{Alignment, Length, Subscription, window};
use cosmic::widget::{button, column, container, divider, icon, mouse_area, row, text, toggler};
use cosmic::{Application, Element};
use desktop::{Event, Mode, Request};
use fuchsia_inspect::Property;

/// The size the applet asks for at start-up; the panel gives it a slot
/// (`applets.rs`'s catalogue) and the real size arrives as a resize.
const APPLET_WIDTH: f32 = 28.0;
const APPLET_HEIGHT: f32 = 36.0;

/// The popup, logical pixels. Sized arithmetically (E5's rule: a popup is
/// opened at a size before its content is laid out): padding 2x12, three rows
/// of 32, the divider 1, three gaps of 12, and a little slack.
const POPUP_WIDTH: u32 = 320;
const POPUP_HEIGHT: u32 = 164;

/// `root/display_applet`: what a scenario waits on.
struct AppletInspect {
    mode: fuchsia_inspect::StringProperty,
    tiling: fuchsia_inspect::BoolProperty,
    keep_screen_on: fuchsia_inspect::BoolProperty,
    popup_open: fuchsia_inspect::BoolProperty,
    _node: fuchsia_inspect::Node,
}

impl AppletInspect {
    fn new() -> AppletInspect {
        let node = fuchsia_inspect::component::inspector().root().create_child("display_applet");
        AppletInspect {
            mode: node.create_string("mode", ""),
            tiling: node.create_bool("tiling", false),
            keep_screen_on: node.create_bool("keep_screen_on", false),
            popup_open: node.create_bool("popup_open", false),
            _node: node,
        }
    }
}

pub struct DisplayApplet {
    core: Core,
    /// `None` until the settings service has answered.
    mode: Option<Mode>,
    tiling: bool,
    keep_screen_on: bool,
    popup: Option<window::Id>,
    /// The applet's own surface height (the popup hangs from it).
    height: f32,
    inspect: AppletInspect,
}

#[derive(Clone, Debug)]
pub enum Message {
    Changed(Event),
    /// A control was used. What shows follows the service's answer.
    Ask(Request),
    /// Left click: open or close the popup.
    Toggle,
    /// The applet's own view koid, which only the raw window handle carries.
    PopupReady(u64),
    PopupClosed(window::Id),
    Resized(window::Id, f32),
}

impl DisplayApplet {
    fn popup_content(&self) -> Element<'_, Message> {
        let spacing = cosmic::theme::spacing();
        let choice = |label: String, mode: Mode| {
            let class = if self.mode == Some(mode) {
                cosmic::theme::Button::Suggested
            } else {
                cosmic::theme::Button::Standard
            };
            button::custom(container(text::body(label)).center(Length::Fill))
                .class(class)
                .width(Length::Fill)
                .height(Length::Fixed(32.0))
                .on_press(Message::Ask(Request::Mode(mode)))
        };
        let modes = row![
            choice(fl!("light"), Mode::Light),
            choice(fl!("dark"), Mode::Dark),
            choice(fl!("auto"), Mode::Auto),
        ]
        .spacing(spacing.space_xs);

        let switch = |label: String, on: bool, ask: fn(bool) -> Request| {
            row![
                text::body(label).width(Length::Fill),
                toggler(on).on_toggle(move |on| Message::Ask(ask(on))),
            ]
            .height(Length::Fixed(32.0))
            .align_y(Alignment::Center)
        };
        column![
            modes,
            divider::horizontal::default(),
            switch(fl!("tile-windows"), self.tiling, Request::Tiling),
            switch(fl!("keep-screen-on"), self.keep_screen_on, Request::KeepScreenOn),
        ]
        .spacing(spacing.space_s)
        .into()
    }
}

impl Application for DisplayApplet {
    type Executor = cosmic::executor::Default;
    type Flags = ();
    type Message = Message;
    const APP_ID: &'static str = "org.camelliadesktop.DisplayApplet";

    fn core(&self) -> &Core {
        &self.core
    }

    fn core_mut(&mut self) -> &mut Core {
        &mut self.core
    }

    fn init(mut core: Core, _flags: ()) -> (Self, Task<Message>) {
        // The applet flag block (the clock's; E2 §9).
        core.window.show_headerbar = false;
        core.window.content_container = false;
        core.window.sharp_corners = true;
        core.window.show_maximize = false;
        core.window.show_minimize = false;
        core.window.show_close = false;
        core.window.use_template = false;
        core.window.border_padding = Some(0);
        desktop::start();
        let applet = DisplayApplet {
            core,
            mode: None,
            tiling: false,
            keep_screen_on: false,
            popup: None,
            height: APPLET_HEIGHT,
            inspect: AppletInspect::new(),
        };
        (applet, Task::none())
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Changed(Event::Mode(mode)) => {
                self.mode = Some(mode);
                self.inspect.mode.set(match mode {
                    Mode::Light => "light",
                    Mode::Dark => "dark",
                    Mode::Auto => "auto",
                });
            }
            Message::Changed(Event::Desktop { tiling, keep_screen_on }) => {
                self.tiling = tiling;
                self.keep_screen_on = keep_screen_on;
                self.inspect.tiling.set(tiling);
                self.inspect.keep_screen_on.set(keep_screen_on);
            }
            Message::Ask(request) => desktop::send(request),
            Message::Toggle => {
                if let Some(id) = self.popup.take() {
                    self.inspect.popup_open.set(false);
                    return window::close(id);
                }
                // The clock's path (A8 phase 4d): the popup is anchored to
                // this applet's own view, which only the raw handle names.
                let Some(id) = self.core.main_window_id() else { return Task::none() };
                return cosmic::iced::runtime::window::run_with_handle(id, |handle| match handle.as_raw() {
                    cosmic::iced::runtime::window::raw_window_handle::RawWindowHandle::Fuchsia(f) => {
                        Some(f.view_ref_koid)
                    }
                    _ => None,
                })
                .map(|koid: Option<u64>| match koid {
                    Some(k) => cosmic::Action::App(Message::PopupReady(k)),
                    None => {
                        log::warn!("F10: the display applet's window handle is not a Fuchsia one");
                        cosmic::Action::None
                    }
                });
            }
            Message::PopupReady(koid) => {
                if self.popup.is_some() {
                    return Task::none();
                }
                let positioner = winit_fuchsia_runtime::popup::Positioner {
                    offset_y: winit_fuchsia_runtime::popup::bar_menu_gap(),
                    ..winit_fuchsia_runtime::popup::Positioner::menu_under(
                        (0, 0, APPLET_WIDTH as u32, self.height as u32),
                        (POPUP_WIDTH, POPUP_HEIGHT),
                    )
                };
                if let Err(e) = winit_fuchsia_runtime::popup::open(koid, positioner) {
                    log::warn!("F10: the display applet's CreatePopup failed: {e}");
                    return Task::none();
                }
                let (id, spawn) = window::open(window::Settings {
                    size: cosmic::iced::Size::new(POPUP_WIDTH as f32, POPUP_HEIGHT as f32),
                    // A dismissal closes it in iced too, never leaking it (M1 §10.7);
                    // never resizable: no CSD border to turn a click into a resize (T5a).
                    exit_on_close_request: true,
                    resizable: false,
                    decorations: false,
                    ..Default::default()
                });
                self.popup = Some(id);
                self.inspect.popup_open.set(true);
                return spawn.map(|_| cosmic::Action::None);
            }
            Message::PopupClosed(id) => {
                if self.popup == Some(id) {
                    self.popup = None;
                    self.inspect.popup_open.set(false);
                }
            }
            Message::Resized(id, height) => {
                if self.core.main_window_id() == Some(id) {
                    self.height = height;
                }
            }
        }
        Task::none()
    }

    fn view_window(&self, id: window::Id) -> Element<'_, Message> {
        if self.popup == Some(id) {
            let spacing = cosmic::theme::spacing();
            return container(self.popup_content())
                .padding(spacing.space_s)
                .width(Length::Fill)
                .height(Length::Fill)
                .center_y(Length::Fill)
                // The popover surface the clock's calendar wears (E2 §11:
                // `background.base`, its own `on`, `radius_m` to meet the
                // WM's shadow cut).
                .class(cosmic::style::Container::custom(|theme| {
                    let cosmic = theme.cosmic();
                    let surface = cosmic.background(theme.transparent);
                    cosmic::iced::widget::container::Style {
                        icon_color: Some(cosmic::iced::Color::from(surface.on)),
                        text_color: Some(cosmic::iced::Color::from(surface.on)),
                        background: Some(cosmic::iced::Background::Color(
                            cosmic::iced::Color::from(surface.base),
                        )),
                        border: cosmic::iced::Border {
                            radius: cosmic.corner_radii.radius_m.into(),
                            width: 1.0,
                            color: cosmic::iced::Color::from(surface.divider),
                        },
                        shadow: Default::default(),
                        snap: true,
                    }
                }))
                .into();
        }
        self.view()
    }

    fn subscription(&self) -> Subscription<Message> {
        Subscription::batch([
            Subscription::run(desktop::events).map(Message::Changed),
            // The window manager dismisses a popup with an ordinary
            // `CloseRequested` (A8 phase 3), as for the clock.
            cosmic::iced::event::listen_with(|event, _, id| match event {
                cosmic::iced::Event::Window(window::Event::Closed)
                | cosmic::iced::Event::Window(window::Event::CloseRequested) => {
                    Some(Message::PopupClosed(id))
                }
                cosmic::iced::Event::Window(window::Event::Resized(size)) => {
                    Some(Message::Resized(id, size.height))
                }
                _ => None,
            }),
        ])
    }

    fn view(&self) -> Element<'_, Message> {
        mouse_area(
            container(icon::from_name("display-symbolic").size(16))
                .center(Length::Fill)
                // Transparent: the panel's own background shows through.
                .class(cosmic::style::Container::Transparent),
        )
        .on_press(Message::Toggle)
        .into()
    }
}

#[fuchsia::main(logging_tags = ["camellia", "camellia_display_applet"])]
async fn main() -> Result<(), anyhow::Error> {
    log::info!("camellia_display_applet starting");
    winit_fuchsia_runtime::bootstrap_as(winit_fuchsia_runtime::shell::SurfaceRole::ShellSurface)
        .await?;
    let settings = Settings::default()
        .resizable(Some(0.0))
        .size(cosmic::iced::Size::new(APPLET_WIDTH, APPLET_HEIGHT));
    cosmic::app::run::<DisplayApplet>(settings, ())?;
    Ok(())
}
