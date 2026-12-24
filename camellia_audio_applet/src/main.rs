// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! `camellia_audio_applet` (F5) -- the panel's volume.
//!
//! An icon for the level and mute (`camellia_volume::icon`); the wheel over
//! it steps the volume 5% a notch, as a key does; a click opens a popup with
//! the level slider, the mute switch and the output's name (read-only: no
//! platform API chooses the output). setui owns the value
//! (`fuchsia.settings.Audio`); this applet is a client, as the on-screen
//! display is. A static child of the panel, offered setui's Audio and the
//! device enumerator and nothing else beyond the drawing set (F0).
//! See //src/camellia/documentation/f5_audio_volume_osd.md.

camellia_l10n::catalogue!();

mod audio;
mod state;

use camellia_l10n::fl;
use camellia_volume::Volume;
use cosmic::app::{Core, Settings, Task};
use cosmic::iced::{Alignment, Length, Subscription, mouse, window};
use cosmic::widget::{column, container, divider, icon, mouse_area, row, slider, text, toggler};
use cosmic::{Application, Element};
use fuchsia_inspect::Property;
use state::{DragWrites, Wheel, WheelSteps};
use std::time::{Duration, Instant};

/// The size the applet asks for at start-up; the panel gives it a slot
/// (`applets.rs`'s catalogue) and the real size arrives as a resize.
const APPLET_WIDTH: f32 = 28.0;
const APPLET_HEIGHT: f32 = 36.0;

/// The popup, logical pixels. Sized arithmetically (E5's rule: a popup is
/// opened at a size before its content is laid out): padding 2x16, the
/// slider row 32, the mute row 32, the divider 1, the output row 24, three
/// gaps of 12, and a little slack.
const POPUP_WIDTH: u32 = 320;
const POPUP_HEIGHT: u32 = 176;
/// The percentage label's column, so the slider does not move as it changes.
const PERCENT_W: f32 = 44.0;

/// How long a write may go unanswered before the display gives up waiting
/// for it and shows setui's own value (`camellia_volume::Echo`).
const SETTLE: Duration = Duration::from_secs(1);

/// `root/audio_applet`: what a scenario waits on.
struct AppletInspect {
    level_percent: fuchsia_inspect::UintProperty,
    muted: fuchsia_inspect::BoolProperty,
    popup_open: fuchsia_inspect::BoolProperty,
    _node: fuchsia_inspect::Node,
}

impl AppletInspect {
    fn new() -> AppletInspect {
        let node = fuchsia_inspect::component::inspector().root().create_child("audio_applet");
        AppletInspect {
            level_percent: node.create_uint("level_percent", 0),
            muted: node.create_bool("muted", false),
            popup_open: node.create_bool("popup_open", false),
            _node: node,
        }
    }
}

pub struct AudioApplet {
    core: Core,
    /// The volume shown; `None` until setui has answered.
    volume: Option<Volume>,
    /// This applet's writes in flight against setui's reports.
    echo: camellia_volume::Echo,
    /// The output's name; `None` until the enumerator answers, `Some(None)`
    /// when there is no output.
    output: Option<Option<String>>,
    wheel: WheelSteps,
    drag: DragWrites,
    /// The slider's value while it is dragged, percent.
    dragging: Option<f32>,
    /// Bumped by every write; a settle timer for an earlier one is ignored.
    generation: u64,
    popup: Option<window::Id>,
    /// The applet's own surface height (the popup hangs from it).
    height: f32,
    inspect: AppletInspect,
}

#[derive(Clone, Debug)]
pub enum Message {
    Audio(audio::Event),
    /// Left click: open or close the popup.
    Toggle,
    /// The wheel over the icon.
    Scroll(Wheel),
    /// The slider moved, percent.
    Drag(f32),
    /// The slider was let go.
    Release,
    Mute(bool),
    /// The write of this generation has had [`SETTLE`] to be echoed.
    Settle(u64),
    /// The applet's own view koid, which only the raw window handle carries.
    PopupReady(u64),
    PopupClosed(window::Id),
    Resized(window::Id, f32),
}

impl AudioApplet {
    fn show(&mut self, volume: Volume) {
        self.volume = Some(volume);
        self.inspect.level_percent.set(u64::from(camellia_volume::percent(volume)));
        self.inspect.muted.set(volume.muted);
    }

    /// Show `volume` at once and write it; setui's report follows.
    fn write(&mut self, volume: Volume) -> Task<Message> {
        self.show(volume);
        self.echo.wrote(volume);
        audio::set(volume);
        self.generation += 1;
        let generation = self.generation;
        Task::perform(winit_fuchsia_runtime::shell::delay(SETTLE), move |()| {
            cosmic::Action::App(Message::Settle(generation))
        })
    }

    fn popup_content(&self) -> Element<'_, Message> {
        let spacing = cosmic::theme::spacing();
        let volume = self.volume.unwrap_or(Volume { level: 0.0, muted: true });
        let value = self.dragging.unwrap_or(volume.level * 100.0);
        let level = row![
            icon::from_name(camellia_volume::icon(volume)).size(20),
            slider(0.0..=100.0, value, Message::Drag)
                .on_release(Message::Release)
                .width(Length::Fill),
            container(text::body(camellia_l10n::format::percent(value / 100.0)))
                .width(Length::Fixed(PERCENT_W))
                .align_x(Alignment::End),
        ]
        .spacing(spacing.space_s)
        .align_y(Alignment::Center);

        let mute = row![
            text::body(fl!("mute")),
            container(toggler(volume.muted).on_toggle(Message::Mute))
                .width(Length::Fill)
                .align_x(Alignment::End),
        ]
        .align_y(Alignment::Center);

        let output = match &self.output {
            Some(Some(name)) => name.clone(),
            Some(None) => fl!("no-output"),
            None => String::new(),
        };
        let output =
            row![icon::from_name("audio-speakers-symbolic").size(16), text::caption(output),]
                .spacing(spacing.space_xs)
                .align_y(Alignment::Center);

        column![level, mute, divider::horizontal::default(), output].spacing(spacing.space_s).into()
    }
}

impl Application for AudioApplet {
    type Executor = cosmic::executor::Default;
    type Flags = ();
    type Message = Message;
    const APP_ID: &'static str = "org.camelliadesktop.AudioApplet";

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
        // Before any subscription runs (the F0 lesson).
        audio::start();
        let applet = AudioApplet {
            core,
            volume: None,
            echo: camellia_volume::Echo::default(),
            output: None,
            wheel: WheelSteps::default(),
            drag: DragWrites::default(),
            dragging: None,
            generation: 0,
            popup: None,
            height: APPLET_HEIGHT,
            inspect: AppletInspect::new(),
        };
        (applet, Task::none())
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Audio(audio::Event::Volume(reported)) => {
                if let Some(volume) = self.echo.reported(reported) {
                    self.show(volume);
                }
            }
            Message::Audio(audio::Event::Output(name)) => self.output = Some(name),
            Message::Scroll(wheel) => {
                let steps = self.wheel.feed(wheel);
                if let (Some(current), true) = (self.volume, steps != 0) {
                    return self.write(state::step_by(current, steps));
                }
            }
            Message::Drag(percent) => {
                self.dragging = Some(percent);
                if self.drag.moved(Instant::now()) {
                    // Moving the slider unmutes, as a step up does.
                    return self.write(Volume { level: percent / 100.0, muted: false });
                }
            }
            Message::Release => {
                self.drag.released();
                if let Some(percent) = self.dragging.take() {
                    return self.write(Volume { level: percent / 100.0, muted: false });
                }
            }
            Message::Mute(muted) => {
                if let Some(current) = self.volume {
                    return self.write(Volume { muted, ..current });
                }
            }
            Message::Settle(generation) => {
                if generation == self.generation {
                    if let Some(volume) = self.echo.settle() {
                        log::warn!(
                            "F5: setui kept {}%, not the applet's level",
                            camellia_volume::percent(volume)
                        );
                        self.show(volume);
                    }
                }
            }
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
                        log::warn!("F5: the audio applet's window handle is not a Fuchsia one");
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
                    log::warn!("F5: the audio applet's CreatePopup failed: {e}");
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
                    // A drag cut short by the dismissal still lands.
                    self.drag.released();
                    if let Some(percent) = self.dragging.take() {
                        return self.write(Volume { level: percent / 100.0, muted: false });
                    }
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
            Subscription::run(audio::events).map(Message::Audio),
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
        let name = match self.volume {
            Some(volume) => camellia_volume::icon(volume),
            None => "audio-volume-muted-symbolic",
        };
        mouse_area(
            container(icon::from_name(name).size(16))
                .width(Length::Fill)
                .height(Length::Fill)
                .center_x(Length::Fill)
                .center_y(Length::Fill)
                // Transparent: the panel's own background shows through.
                .class(cosmic::style::Container::Transparent),
        )
        .on_press(Message::Toggle)
        .on_scroll(|delta| {
            Message::Scroll(match delta {
                mouse::ScrollDelta::Lines { y, .. } => Wheel::Lines(y),
                mouse::ScrollDelta::Pixels { y, .. } => Wheel::Pixels(y),
            })
        })
        .into()
    }
}

#[fuchsia::main(logging_tags = ["camellia", "camellia_audio_applet"])]
async fn main() -> Result<(), anyhow::Error> {
    log::info!("camellia_audio_applet starting");
    winit_fuchsia_runtime::bootstrap_as(winit_fuchsia_runtime::shell::SurfaceRole::ShellSurface)
        .await?;
    let settings = Settings::default()
        .resizable(Some(0.0))
        .size(cosmic::iced::Size::new(APPLET_WIDTH, APPLET_HEIGHT));
    cosmic::app::run::<AudioApplet>(settings, ())?;
    Ok(())
}
