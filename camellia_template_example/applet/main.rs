// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Template Example's panel applet: its icon, whose click opens a popup. The panel shows
//! it once the user allows it (`panel.applet` in app.ron).

camellia_l10n::catalogue!();

use camellia_l10n::fl;
use cosmic::app::{Core, Settings, Task};
use cosmic::iced::{Length, Subscription, window};
use cosmic::widget::{container, icon, mouse_area, text};
use cosmic::{Application, Element};

/// The slot the panel gives it: `applet.width` in app.ron, and the bar's height.
const WIDTH: f32 = 28.0;
const HEIGHT: f32 = 36.0;
const POPUP: (u32, u32) = (240, 80);
const ICON: &[u8] = include_bytes!("../icon.svg");

pub struct Applet {
    core: Core,
    popup: Option<window::Id>,
}

#[derive(Clone, Debug)]
pub enum Message {
    Toggle,
    /// The applet's own view, which its popup hangs from.
    PopupReady(u64),
    PopupClosed(window::Id),
}

impl Application for Applet {
    type Executor = cosmic::executor::Default;
    type Flags = ();
    type Message = Message;
    const APP_ID: &'static str = "org.camelliadesktop.test.Template.Applet";

    fn core(&self) -> &Core {
        &self.core
    }

    fn core_mut(&mut self) -> &mut Core {
        &mut self.core
    }

    fn init(mut core: Core, _flags: ()) -> (Self, Task<Message>) {
        // No window furniture: the panel is the frame.
        core.window.show_headerbar = false;
        core.window.content_container = false;
        core.window.sharp_corners = true;
        core.window.show_maximize = false;
        core.window.show_minimize = false;
        core.window.show_close = false;
        core.window.use_template = false;
        core.window.border_padding = Some(0);
        (Applet { core, popup: None }, Task::none())
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Toggle => {
                if let Some(id) = self.popup.take() {
                    return window::close(id);
                }
                let Some(id) = self.core.main_window_id() else { return Task::none() };
                use cosmic::iced::runtime::window::raw_window_handle::RawWindowHandle;
                return cosmic::iced::runtime::window::run_with_handle(id, |handle| {
                    match handle.as_raw() {
                        RawWindowHandle::Fuchsia(f) => Some(f.view_ref_koid),
                        _ => None,
                    }
                })
                .map(|koid: Option<u64>| match koid {
                    Some(koid) => cosmic::Action::App(Message::PopupReady(koid)),
                    None => cosmic::Action::None,
                });
            }
            Message::PopupReady(koid) => {
                use winit_fuchsia_runtime::popup;
                let positioner = popup::Positioner {
                    offset_y: popup::bar_menu_gap(),
                    ..popup::Positioner::menu_under((0, 0, WIDTH as u32, HEIGHT as u32), POPUP)
                };
                if let Err(e) = popup::open(koid, positioner) {
                    log::warn!("the popup did not open: {e}");
                    return Task::none();
                }
                let (id, spawn) = window::open(window::Settings {
                    size: cosmic::iced::Size::new(POPUP.0 as f32, POPUP.1 as f32),
                    exit_on_close_request: true,
                    resizable: false,
                    decorations: false,
                    ..Default::default()
                });
                self.popup = Some(id);
                return spawn.map(|_| cosmic::Action::None);
            }
            Message::PopupClosed(id) => {
                if self.popup == Some(id) {
                    self.popup = None;
                }
            }
        }
        Task::none()
    }

    fn view_window(&self, id: window::Id) -> Element<'_, Message> {
        if self.popup == Some(id) {
            return container(text::body(fl!("welcome")))
                .padding(16)
                .width(Length::Fill)
                .height(Length::Fill)
                .class(cosmic::style::Container::Card)
                .into();
        }
        self.view()
    }

    fn subscription(&self) -> Subscription<Message> {
        // A press outside dismisses the popup, as an ordinary close request.
        cosmic::iced::event::listen_with(|event, _, id| match event {
            cosmic::iced::Event::Window(window::Event::Closed)
            | cosmic::iced::Event::Window(window::Event::CloseRequested) => {
                Some(Message::PopupClosed(id))
            }
            _ => None,
        })
    }

    fn view(&self) -> Element<'_, Message> {
        mouse_area(
            container(icon::from_svg_bytes(ICON).icon().size(16))
                .center(Length::Fill)
                // The panel's own background shows through.
                .class(cosmic::style::Container::Transparent),
        )
        .on_press(Message::Toggle)
        .into()
    }
}

#[fuchsia::main(logging_tags = ["camellia", "camellia_template_example_applet"])]
async fn main() -> Result<(), anyhow::Error> {
    log::info!("camellia_template_example_applet starting");
    winit_fuchsia_runtime::bootstrap_as(winit_fuchsia_runtime::shell::SurfaceRole::ShellSurface)
        .await?;
    // No resize edges: they would take the clicks at the slot's sides.
    let settings =
        Settings::default().resizable(Some(0.0)).size(cosmic::iced::Size::new(WIDTH, HEIGHT));
    cosmic::app::run::<Applet>(settings, ())?;
    Ok(())
}
