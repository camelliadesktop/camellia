// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! `camellia_test_applet` (F8, test only): a third-party applet for the
//! acceptance. It draws a label; a click opens a popup; a **right click
//! panics** (the crash). With `CAMELLIA_TEST_APPLET_MODE=hang` (its second
//! package's manifest) it never serves its view (the hang). Never in a
//! release image. See //src/camellia/documentation/f8_third_party_applets.md §5.

use cosmic::app::{Core, Settings, Task};
use cosmic::iced::{Length, Subscription, window};
use cosmic::widget::{container, mouse_area, text};
use cosmic::{Application, Element};

const WIDTH: f32 = 72.0;
const HEIGHT: f32 = 36.0;
const POPUP: (u32, u32) = (240, 80);

pub struct TestApplet {
    core: Core,
    popup: Option<window::Id>,
}

#[derive(Clone, Debug)]
pub enum Message {
    Toggle,
    Crash,
    PopupReady(u64),
    PopupClosed(window::Id),
}

impl Application for TestApplet {
    type Executor = cosmic::executor::Default;
    type Flags = ();
    type Message = Message;
    const APP_ID: &'static str = "org.camelliadesktop.test.Applet";

    fn core(&self) -> &Core {
        &self.core
    }

    fn core_mut(&mut self) -> &mut Core {
        &mut self.core
    }

    fn init(mut core: Core, _flags: ()) -> (Self, Task<Message>) {
        core.window.show_headerbar = false;
        core.window.content_container = false;
        core.window.sharp_corners = true;
        core.window.show_maximize = false;
        core.window.show_minimize = false;
        core.window.show_close = false;
        core.window.use_template = false;
        core.window.border_padding = Some(0);
        (TestApplet { core, popup: None }, Task::none())
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Crash => panic!("F8 test applet: the crash the acceptance asks for"),
            Message::Toggle => {
                if let Some(id) = self.popup.take() {
                    return window::close(id);
                }
                let Some(id) = self.core.main_window_id() else { return Task::none() };
                return cosmic::iced::runtime::window::run_with_handle(id, |handle| match handle.as_raw() {
                    cosmic::iced::runtime::window::raw_window_handle::RawWindowHandle::Fuchsia(f) => {
                        Some(f.view_ref_koid)
                    }
                    _ => None,
                })
                .map(|koid: Option<u64>| match koid {
                    Some(k) => cosmic::Action::App(Message::PopupReady(k)),
                    None => cosmic::Action::None,
                });
            }
            Message::PopupReady(koid) => {
                let positioner = winit_fuchsia_runtime::popup::Positioner {
                    offset_y: winit_fuchsia_runtime::popup::bar_menu_gap(),
                    ..winit_fuchsia_runtime::popup::Positioner::menu_under(
                        (0, 0, WIDTH as u32, HEIGHT as u32),
                        POPUP,
                    )
                };
                if winit_fuchsia_runtime::popup::open(koid, positioner).is_err() {
                    return Task::none();
                }
                let (id, spawn) = window::open(window::Settings {
                    size: cosmic::iced::Size::new(POPUP.0 as f32, POPUP.1 as f32),
                    // A dismissal closes it in iced too, never leaking it (M1 §10.7);
                    // never resizable: no CSD border to turn a click into a resize (T5a).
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
            return container(text::body("A third-party applet"))
                .padding(16)
                .width(Length::Fill)
                .height(Length::Fill)
                .class(cosmic::style::Container::Card)
                .into();
        }
        self.view()
    }

    fn subscription(&self) -> Subscription<Message> {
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
            container(text::body("Test"))
                .width(Length::Fill)
                .height(Length::Fill)
                .center_x(Length::Fill)
                .center_y(Length::Fill)
                .class(cosmic::style::Container::Transparent),
        )
        .on_press(Message::Toggle)
        .on_right_press(Message::Crash)
        .into()
    }
}

#[fuchsia::main(logging_tags = ["camellia", "camellia_test_applet"])]
async fn main() -> Result<(), anyhow::Error> {
    if std::env::var("CAMELLIA_TEST_APPLET_MODE").as_deref() == Ok("hang") {
        // The hang: never serve the outgoing directory, so the panel's
        // `CreateView2` is never answered and nothing is ever presented.
        log::info!("camellia_test_applet: hanging on purpose");
        futures::future::pending::<()>().await;
    }
    log::info!("camellia_test_applet starting");
    winit_fuchsia_runtime::bootstrap_as(winit_fuchsia_runtime::shell::SurfaceRole::ShellSurface)
        .await?;
    cosmic::app::run::<TestApplet>(
        Settings::default().resizable(Some(0.0)).size(cosmic::iced::Size::new(WIDTH, HEIGHT)),
        (),
    )?;
    Ok(())
}
