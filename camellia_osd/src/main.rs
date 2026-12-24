// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! `camellia_osd` (F5) -- the on-screen display for the volume keys.
//!
//! A shell surface (E6): centred on the display, above fullscreen windows
//! (the `overlay` layer), never taking a click (pointer `none`) or a key --
//! its entry's own values, so it holds no grants (E6 §2.1). It is hidden until a volume key: it then sets setui's
//! volume ±5% (`camellia_volume::step`), shows itself at once
//! (`SetShellProperties { visible: true }`), and hides itself
//! [`HOLD`] (1 s) after the last key; the window manager fades it out over
//! the entry's `hide_fade_ms` (150 ms, a notification's fade). The look is the Mac OS X overlay: a
//! semi-transparent rounded card, a speaker glyph, a segmented bar.
//! See //src/camellia/documentation/f5_audio_volume_osd.md.

mod audio;

use camellia_volume::Volume;
use cosmic::app::{Core, Settings, Task};
use cosmic::iced::{Alignment, Length, Subscription};
use cosmic::widget::{column, container, icon, row};
use cosmic::{Application, Element};
use fuchsia_inspect::{NumericProperty, Property};
use std::time::Duration;

/// The card, logical pixels: the surface is exactly this (`SetShellSize`).
const CARD: f32 = 200.0;
/// The speaker glyph's size.
const GLYPH: u16 = 96;
/// The level bar: segments, each this wide and high, this far apart.
const SEGMENTS: u32 = 16;
const SEGMENT_W: f32 = 8.0;
const SEGMENT_H: f32 = 8.0;
const SEGMENT_GAP: u16 = 2;
/// The card's opacity over what is beneath it (semi-transparent).
const CARD_ALPHA: f32 = 0.78;
/// How long the card stays at full opacity after the last key, before the
/// window manager's fade-out (the entry's `hide_fade_ms`) begins.
const HOLD: Duration = Duration::from_millis(1000);

/// `root/osd`: what a scenario waits on.
struct OsdInspect {
    shown: fuchsia_inspect::UintProperty,
    /// Every show, so a scenario can tell it appeared after it has faded.
    shows_total: fuchsia_inspect::UintProperty,
    level_percent: fuchsia_inspect::UintProperty,
    keys_total: fuchsia_inspect::UintProperty,
    /// The volume keys' listener is registered (a scenario waits for it:
    /// a key before it is lost).
    listening: fuchsia_inspect::BoolProperty,
    _node: fuchsia_inspect::Node,
}

impl OsdInspect {
    fn new() -> OsdInspect {
        let node = fuchsia_inspect::component::inspector().root().create_child("osd");
        OsdInspect {
            shown: node.create_uint("shown", 0),
            shows_total: node.create_uint("shows_total", 0),
            level_percent: node.create_uint("level_percent", 0),
            keys_total: node.create_uint("keys_total", 0),
            listening: node.create_bool("listening", false),
            _node: node,
        }
    }
}

pub struct Osd {
    core: Core,
    /// The volume shown (and stepped from); `None` until setui has answered.
    volume: Option<Volume>,
    /// The keys' writes in flight against setui's reports.
    echo: camellia_volume::Echo,
    shown: bool,
    /// Bumped by every key; a hide timer for an earlier key is ignored.
    generation: u64,
    inspect: OsdInspect,
}

#[derive(Clone, Debug)]
pub enum Message {
    Audio(audio::Event),
    /// The hold after the key of this generation ran out.
    Hide(u64),
}

impl Osd {
    fn show_level(&mut self, volume: Volume) {
        self.volume = Some(volume);
        self.inspect.level_percent.set(u64::from(camellia_volume::percent(volume)));
    }

    fn set_visible(&mut self, visible: bool) {
        if self.shown == visible {
            return;
        }
        self.shown = visible;
        self.inspect.shown.set(visible as u64);
        if visible {
            self.inspect.shows_total.add(1);
        }
        let properties =
            fidl_camellia_window::ShellProperties { visible: Some(visible), ..Default::default() };
        if let Err(e) = winit_fuchsia_runtime::shell::request(
            winit_fuchsia_runtime::shell::Request::SetShellProperties(properties),
        ) {
            log::warn!("F5: could not {} the OSD: {e}", if visible { "show" } else { "hide" });
        }
    }

    /// The card: a glyph above a segmented bar, on a translucent ground.
    fn card(&self) -> Element<'_, Message> {
        let volume = self.volume.unwrap_or(Volume { level: 0.0, muted: true });
        let lit = camellia_volume::lit(volume, SEGMENTS);
        let mut bar = row::with_capacity(SEGMENTS as usize).spacing(SEGMENT_GAP);
        for i in 0..SEGMENTS {
            bar = bar.push(
                container(
                    cosmic::widget::Space::new()
                        .width(Length::Fixed(SEGMENT_W))
                        .height(Length::Fixed(SEGMENT_H)),
                )
                .class(segment(i < lit)),
            );
        }
        container(
            column::with_capacity(2)
                .spacing(18)
                .align_x(Alignment::Center)
                .push(icon::from_name(camellia_volume::icon(volume)).size(GLYPH))
                .push(bar),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Alignment::Center)
        .align_y(Alignment::Center)
        .class(card())
        .into()
    }
}

/// The card's ground: the theme's surface, translucent, its own corners.
fn card() -> cosmic::style::Container<'static> {
    cosmic::style::Container::custom(|theme| {
        let cosmic = theme.cosmic();
        let surface = cosmic.background(theme.transparent);
        let mut ground = cosmic::iced::Color::from(surface.base);
        ground.a = CARD_ALPHA;
        cosmic::iced::widget::container::Style {
            icon_color: Some(cosmic::iced::Color::from(surface.on)),
            text_color: Some(cosmic::iced::Color::from(surface.on)),
            background: Some(cosmic::iced::Background::Color(ground)),
            border: cosmic::iced::Border {
                radius: cosmic.corner_radii.radius_l.into(),
                ..Default::default()
            },
            shadow: Default::default(),
            snap: true,
        }
    })
}

/// One bar segment: the surface's `on` colour, lit or faint.
fn segment(lit: bool) -> cosmic::style::Container<'static> {
    cosmic::style::Container::custom(move |theme| {
        let surface = theme.cosmic().background(theme.transparent);
        let mut colour = cosmic::iced::Color::from(surface.on);
        colour.a = if lit { 1.0 } else { 0.22 };
        cosmic::iced::widget::container::Style {
            background: Some(cosmic::iced::Background::Color(colour)),
            border: cosmic::iced::Border { radius: 1.0.into(), ..Default::default() },
            ..Default::default()
        }
    })
}

impl Application for Osd {
    type Executor = cosmic::executor::Default;
    type Flags = ();
    type Message = Message;
    const APP_ID: &'static str = "org.camelliadesktop.Osd";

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
        // Before any subscription runs (the F0 lesson).
        audio::start();
        // The surface is the card: centred by the window manager (E4's
        // `center` anchor) at the size reported here.
        if let Err(e) = winit_fuchsia_runtime::shell::set_shell_size(CARD, CARD) {
            log::warn!("F5: could not report the OSD's size: {e}");
        }
        let osd = Osd {
            core,
            volume: None,
            echo: camellia_volume::Echo::default(),
            shown: false,
            generation: 0,
            inspect: OsdInspect::new(),
        };
        (osd, Task::none())
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Audio(audio::Event::Volume(reported)) => {
                if let Some(volume) = self.echo.reported(reported) {
                    self.show_level(volume);
                }
            }
            Message::Audio(audio::Event::Key(direction)) => {
                let Some(current) = self.volume else {
                    log::warn!("F5: a volume key before setui reported a volume; ignored");
                    return Task::none();
                };
                self.inspect.keys_total.add(1);
                let next = camellia_volume::step(current, direction);
                // Shown at once with the new level; setui's answer follows.
                self.show_level(next);
                self.echo.wrote(next);
                audio::set(next);
                self.set_visible(true);
                self.generation += 1;
                let generation = self.generation;
                return Task::perform(winit_fuchsia_runtime::shell::delay(HOLD), move |()| {
                    cosmic::Action::App(Message::Hide(generation))
                });
            }
            Message::Audio(audio::Event::Listening) => self.inspect.listening.set(true),
            Message::Hide(generation) => {
                if generation == self.generation {
                    self.set_visible(false);
                    if let Some(volume) = self.echo.settle() {
                        log::warn!(
                            "F5: setui kept {}%, not the keys' level",
                            camellia_volume::percent(volume)
                        );
                        self.show_level(volume);
                    }
                }
            }
        }
        Task::none()
    }

    fn subscription(&self) -> Subscription<Message> {
        Subscription::run(audio::events).map(Message::Audio)
    }

    fn view(&self) -> Element<'_, Message> {
        self.card()
    }
}

#[fuchsia::main(logging_tags = ["camellia", "camellia_osd"])]
async fn main() -> Result<(), anyhow::Error> {
    log::info!("camellia_osd starting");
    winit_fuchsia_runtime::bootstrap_as(winit_fuchsia_runtime::shell::SurfaceRole::ShellSurface)
        .await?;
    let settings =
        Settings::default().resizable(Some(0.0)).size(cosmic::iced::Size::new(CARD, CARD));
    cosmic::app::run::<Osd>(settings, ())?;
    Ok(())
}
