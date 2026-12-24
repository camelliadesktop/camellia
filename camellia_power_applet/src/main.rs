// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! `camellia_power_applet` (F3) -- the panel's battery, or mains.
//!
//! A machine with a battery shows a drawn battery glyph (cosmic-icons has no
//! level icons): an outline filled in proportion to the level, in the accent
//! colour while charging and red when low. A machine without one shows the
//! mains plug. A click opens a popup saying which, with the level, charging
//! and time remaining. One client of battery_manager
//! (`fuchsia.power.battery.BatteryManager`), offered nothing else beyond the
//! drawing set. See //src/camellia/documentation/f3_power.md.

camellia_l10n::catalogue!();

mod power;
mod source;

use camellia_l10n::fl;
use cosmic::app::{Core, Settings, Task};
use cosmic::iced::{Alignment, Length, Subscription, window};
use cosmic::widget::{column, container, icon, mouse_area, row, text};
use cosmic::{Application, Element};
use fidl_fuchsia_power_battery as battery;
use fuchsia_inspect::Property;
use power::{Battery, Charge, Power};

const APPLET_WIDTH: f32 = 32.0;
const APPLET_HEIGHT: f32 = 36.0;

/// The popup: padding 2x12, three 24-pixel lines and two gaps of 8.
const POPUP_WIDTH: u32 = 300;
const POPUP_HEIGHT: u32 = 112;

/// The drawn glyph: the body's outer size, its outline and the nub.
const BODY_W: f32 = 22.0;
const BODY_H: f32 = 12.0;
const OUTLINE: f32 = 1.5;
const INSET: f32 = 1.5;
const NUB_W: f32 = 2.0;
const NUB_H: f32 = 5.0;

/// The mains plug.
const MAINS_ICON: &str = "plugged-into-power-symbolic";

/// `root/power_applet`: what a scenario waits on.
struct AppletInspect {
    state: fuchsia_inspect::StringProperty,
    level_percent: fuchsia_inspect::UintProperty,
    charging: fuchsia_inspect::BoolProperty,
    popup_open: fuchsia_inspect::BoolProperty,
    /// The popup's second line, in the applet's language (N2).
    status: fuchsia_inspect::StringProperty,
    _node: fuchsia_inspect::Node,
}

impl AppletInspect {
    fn new() -> AppletInspect {
        let node = fuchsia_inspect::component::inspector().root().create_child("power_applet");
        AppletInspect {
            state: node.create_string("state", "mains"),
            level_percent: node.create_uint("level_percent", 0),
            charging: node.create_bool("charging", false),
            popup_open: node.create_bool("popup_open", false),
            status: node.create_string("status", ""),
            _node: node,
        }
    }
}

pub struct PowerApplet {
    core: Core,
    power: Power,
    popup: Option<window::Id>,
    height: f32,
    inspect: AppletInspect,
}

#[derive(Clone, Debug)]
pub enum Message {
    Battery(battery::BatteryInfo),
    Toggle,
    PopupReady(u64),
    PopupClosed(window::Id),
    Resized(window::Id, f32),
}

/// The glyph's fill colour: the accent while charging, red when low, else
/// the text colour.
fn fill_colour(b: &Battery) -> cosmic::style::Container<'static> {
    let charging = b.charge == Charge::Charging;
    let low = b.low();
    cosmic::style::Container::custom(move |theme| {
        let cosmic = theme.cosmic();
        let colour = if charging {
            cosmic.accent_color()
        } else if low {
            cosmic.destructive_color()
        } else {
            cosmic.background(theme.transparent).on
        };
        cosmic::iced::widget::container::Style {
            background: Some(cosmic::iced::Background::Color(cosmic::iced::Color::from(colour))),
            border: cosmic::iced::Border { radius: 1.0.into(), ..Default::default() },
            ..Default::default()
        }
    })
}

/// The body's outline (and the nub's fill), in the text colour.
fn outline(filled: bool) -> cosmic::style::Container<'static> {
    cosmic::style::Container::custom(move |theme| {
        let on = cosmic::iced::Color::from(theme.cosmic().background(theme.transparent).on);
        cosmic::iced::widget::container::Style {
            background: filled.then_some(cosmic::iced::Background::Color(on)),
            border: cosmic::iced::Border {
                radius: 2.5.into(),
                width: if filled { 0.0 } else { OUTLINE },
                color: on,
            },
            ..Default::default()
        }
    })
}

/// The drawn battery: an outline, a fill in proportion, a nub.
fn battery_glyph(b: &Battery, scale: f32) -> Element<'static, Message> {
    let inner = BODY_W * scale - 2.0 * (OUTLINE + INSET) * scale;
    let fill_w = (inner * b.level / 100.0).max(if b.level > 0.0 { 1.0 } else { 0.0 });
    let fill =
        container(cosmic::widget::Space::new().width(Length::Fixed(fill_w)).height(Length::Fill))
            .class(fill_colour(b));
    let body = container(fill)
        .padding((OUTLINE + INSET) * scale)
        .width(Length::Fixed(BODY_W * scale))
        .height(Length::Fixed(BODY_H * scale))
        .class(outline(false));
    let nub = container(cosmic::widget::Space::new())
        .width(Length::Fixed(NUB_W * scale))
        .height(Length::Fixed(NUB_H * scale))
        .class(outline(true));
    row![body, nub].align_y(Alignment::Center).spacing(0.5 * scale).into()
}

impl PowerApplet {
    fn publish(&self) {
        match self.power {
            Power::Mains => {
                self.inspect.state.set("mains");
                self.inspect.level_percent.set(0);
                self.inspect.charging.set(false);
                self.inspect.status.set(&fl!("no-battery"));
            }
            Power::Battery(b) => {
                self.inspect.state.set("battery");
                self.inspect.level_percent.set(u64::from(b.percent()));
                self.inspect.charging.set(b.charge == Charge::Charging);
                self.inspect.status.set(&camellia_l10n::plain(&b.state_line()));
            }
        }
    }

    fn popup_content(&self) -> Element<'_, Message> {
        let spacing = cosmic::theme::spacing();
        let (lead, first, second, third): (Element<'_, Message>, String, String, String) =
            match self.power {
                Power::Mains => (
                    icon::from_name(MAINS_ICON).size(20).into(),
                    fl!("on-mains-power"),
                    fl!("no-battery"),
                    String::new(),
                ),
                Power::Battery(b) => (
                    battery_glyph(&b, 1.25),
                    fl!("level", percent = b.percent().to_string()),
                    b.state_line(),
                    b.source_line(),
                ),
            };
        let mut lines =
            column![text::heading(first), text::body(second)].spacing(spacing.space_xxs);
        if !third.is_empty() {
            lines = lines.push(text::caption(third));
        }
        row![container(lead).width(Length::Fixed(36.0)).center_x(Length::Fixed(36.0)), lines]
            .spacing(spacing.space_s)
            .align_y(Alignment::Center)
            .into()
    }
}

impl Application for PowerApplet {
    type Executor = cosmic::executor::Default;
    type Flags = ();
    type Message = Message;
    const APP_ID: &'static str = "org.camelliadesktop.PowerApplet";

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
        source::start();
        let applet = PowerApplet {
            core,
            power: Power::Mains,
            popup: None,
            height: APPLET_HEIGHT,
            inspect: AppletInspect::new(),
        };
        applet.publish();
        (applet, Task::none())
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Battery(info) => {
                self.power = power::of(Some(&info));
                self.publish();
            }
            Message::Toggle => {
                if let Some(id) = self.popup.take() {
                    self.inspect.popup_open.set(false);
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
                    None => {
                        log::warn!("F3: the power applet's window handle is not a Fuchsia one");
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
                    log::warn!("F3: the power applet's CreatePopup failed: {e}");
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
                // The popover surface the clock's calendar wears (E2 §11).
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
            Subscription::run(source::events).map(Message::Battery),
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
        let glyph: Element<'_, Message> = match &self.power {
            Power::Mains => icon::from_name(MAINS_ICON).size(16).into(),
            Power::Battery(b) => battery_glyph(b, 1.0),
        };
        mouse_area(
            container(glyph)
                .width(Length::Fill)
                .height(Length::Fill)
                .center_x(Length::Fill)
                .center_y(Length::Fill)
                .class(cosmic::style::Container::Transparent),
        )
        .on_press(Message::Toggle)
        .into()
    }
}

#[fuchsia::main(logging_tags = ["camellia", "camellia_power_applet"])]
async fn main() -> Result<(), anyhow::Error> {
    log::info!("camellia_power_applet starting");
    winit_fuchsia_runtime::bootstrap_as(winit_fuchsia_runtime::shell::SurfaceRole::ShellSurface)
        .await?;
    let settings = Settings::default()
        .resizable(Some(0.0))
        .size(cosmic::iced::Size::new(APPLET_WIDTH, APPLET_HEIGHT));
    cosmic::app::run::<PowerApplet>(settings, ())?;
    Ok(())
}
