// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! `camellia_monitor_applet` (M1) -- the panel's CPU and memory at a
//! glance: two sparklines of the last 20 seconds, CPU over memory, the
//! memory line coloured by the platform's pressure level. A click opens a
//! popup with the last minute's graphs, the figures and the shortcut that
//! opens the System Monitor. Offered `fuchsia.kernel.Stats` and
//! `fuchsia.memorypressure.Provider` beyond the drawing set; off unless the
//! account turns it on (Settings > Dock & Panel). See
//! //src/camellia/documentation/m1_system_monitor.md §5.5.

camellia_l10n::catalogue!();

/// The System Monitor's graph widget and figure formatting, shared by path
/// (the e2e tests' way with the settings store): one look for both.
#[allow(dead_code)]
#[allow(dead_code)]
#[path = "../../camellia_monitor_app/src/graph.rs"]
mod graph;
mod readings;
mod source;

use camellia_l10n::{fl, format};
use camellia_monitor::pressure::Pressure;
use cosmic::app::{Core, Settings, Task};
use cosmic::iced::{Alignment, Length, Subscription, window};
use cosmic::widget::{column, container, mouse_area, row, text};
use cosmic::{Application, Element};
use fuchsia_inspect::Property;
use graph::{Hue, graph};
use readings::{Readings, Update};

const APPLET_WIDTH: f32 = 48.0;
const APPLET_HEIGHT: f32 = 36.0;

/// The bar's two lines and the gap between them; centred in the slot.
const LINE_HEIGHT: f32 = 10.0;
const LINE_GAP: f32 = 3.0;

const POPUP_WIDTH: u32 = 320;
/// The popup's height with every line it always has; the pressure level is
/// one word, so its line never wraps at this width.
const POPUP_HEIGHT: u32 = 224;
/// The "Not available" caption's line, added only when it is shown.
const CAPTION_LINE: u32 = 20;
const POPUP_GRAPH_HEIGHT: f32 = 36.0;

/// What opens the System Monitor (`defaults.ron`, `monitor`), in Settings >
/// Keyboard's words.
const SHORTCUT: &str = "Mod+Shift+Escape";

/// `root/monitor_applet`: what a scenario waits on.
struct AppletInspect {
    samples_total: fuchsia_inspect::UintProperty,
    cpu_percent: fuchsia_inspect::UintProperty,
    memory_percent: fuchsia_inspect::UintProperty,
    pressure: fuchsia_inspect::StringProperty,
    popup_open: fuchsia_inspect::BoolProperty,
    _node: fuchsia_inspect::Node,
}

impl AppletInspect {
    fn new() -> AppletInspect {
        let node = fuchsia_inspect::component::inspector().root().create_child("monitor_applet");
        AppletInspect {
            samples_total: node.create_uint("samples_total", 0),
            cpu_percent: node.create_uint("cpu_percent", 0),
            memory_percent: node.create_uint("memory_percent", 0),
            pressure: node.create_string("pressure", "unknown"),
            popup_open: node.create_bool("popup_open", false),
            _node: node,
        }
    }
}

pub struct MonitorApplet {
    core: Core,
    readings: Readings,
    samples: u64,
    popup: Option<window::Id>,
    height: f32,
    inspect: AppletInspect,
}

#[derive(Clone, Debug)]
pub enum Message {
    Update(Update),
    Toggle,
    PopupReady(u64),
    PopupClosed(window::Id),
    Resized(window::Id, f32),
}

/// The popup's height for what it shows now: the "Not available" caption
/// only takes a line when there is one (set at startup, if ever).
fn popup_height(readings: &Readings) -> u32 {
    POPUP_HEIGHT + if readings.unavailable.is_empty() { 0 } else { CAPTION_LINE }
}

/// The memory line's colour: the pressure level's when it is not normal.
fn memory_hue(pressure: Option<Pressure>) -> Hue {
    match pressure {
        None | Some(Pressure::Normal) => Hue::Purple,
        Some(Pressure::Warning) => Hue::Warning,
        Some(Pressure::Critical) => Hue::Destructive,
    }
}

impl MonitorApplet {
    fn publish(&self) {
        let percent = |f: f32| (f.clamp(0.0, 1.0) * 100.0).round() as u64;
        self.inspect.samples_total.set(self.samples);
        self.inspect.cpu_percent.set(self.readings.latest_cpu.map_or(0, percent));
        self.inspect
            .memory_percent
            .set(self.readings.latest_memory.map_or(0, |m| percent(m.used_fraction())));
        self.inspect.pressure.set(match self.readings.pressure {
            None => "unknown",
            Some(Pressure::Normal) => "normal",
            Some(Pressure::Warning) => "warning",
            Some(Pressure::Critical) => "critical",
        });
    }

    fn popup_content(&self) -> Element<'_, Message> {
        let spacing = cosmic::theme::spacing();
        let r = &self.readings;
        let cpu = r.latest_cpu.map_or_else(|| "\u{2013}".into(), format::percent);
        let memory = r.memory_line(format::bytes, format::percent);
        let mut col = column::with_capacity(8)
            .spacing(spacing.space_xxs)
            .push(row![
                text::heading(fl!("cpu")),
                cosmic::widget::space::horizontal(),
                text::body(cpu)
            ])
            .push(graph(&r.cpu, 1.0, Hue::Accent).height(POPUP_GRAPH_HEIGHT))
            .push(row![
                text::heading(fl!("memory")),
                cosmic::widget::space::horizontal(),
                text::body(memory)
            ])
            .push(graph(&r.memory, 1.0, memory_hue(r.pressure)).height(POPUP_GRAPH_HEIGHT))
            .push(text::body(fl!(
                "memory-pressure",
                level = r.pressure.map_or_else(|| "\u{2013}".into(), Pressure::label)
            )));
        if !r.unavailable.is_empty() {
            col = col.push(text::caption(fl!("not-available", what = r.unavailable.join(", "))));
        }
        col.push(text::caption(fl!("shortcut-hint", keys = SHORTCUT))).into()
    }
}

impl Application for MonitorApplet {
    type Executor = cosmic::executor::Default;
    type Flags = ();
    type Message = Message;
    const APP_ID: &'static str = "org.camelliadesktop.MonitorApplet";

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
        let applet = MonitorApplet {
            core,
            readings: Readings::default(),
            samples: 0,
            popup: None,
            height: APPLET_HEIGHT,
            inspect: AppletInspect::new(),
        };
        (applet, Task::none())
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Update(update) => {
                if matches!(update, Update::Machine { .. }) {
                    self.samples += 1;
                }
                self.readings.apply(update);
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
                        log::warn!("M1: the monitor applet's window handle is not a Fuchsia one");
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
                        (POPUP_WIDTH, popup_height(&self.readings)),
                    )
                };
                if let Err(e) = winit_fuchsia_runtime::popup::open(koid, positioner) {
                    log::warn!("M1: the monitor applet's CreatePopup failed: {e}");
                    return Task::none();
                }
                let (id, spawn) = window::open(window::Settings {
                    size: cosmic::iced::Size::new(
                        POPUP_WIDTH as f32,
                        popup_height(&self.readings) as f32,
                    ),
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
            Subscription::run(source::events).map(Message::Update),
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
        let r = &self.readings;
        let lines = column![
            graph(&r.cpu_bar, 1.0, Hue::Accent).height(LINE_HEIGHT),
            graph(&r.memory_bar, 1.0, memory_hue(r.pressure)).height(LINE_HEIGHT),
        ]
        .spacing(LINE_GAP);
        mouse_area(
            container(lines)
                .padding([0.0, 4.0])
                .width(Length::Fill)
                .height(Length::Fill)
                .align_y(Alignment::Center)
                .class(cosmic::style::Container::Transparent),
        )
        .on_press(Message::Toggle)
        .into()
    }
}

#[fuchsia::main(logging_tags = ["camellia", "camellia_monitor_applet"])]
async fn main() -> Result<(), anyhow::Error> {
    log::info!("camellia_monitor_applet starting");
    winit_fuchsia_runtime::bootstrap_as(winit_fuchsia_runtime::shell::SurfaceRole::ShellSurface)
        .await?;
    let settings = Settings::default()
        .resizable(Some(0.0))
        .size(cosmic::iced::Size::new(APPLET_WIDTH, APPLET_HEIGHT));
    cosmic::app::run::<MonitorApplet>(settings, ())?;
    Ok(())
}
