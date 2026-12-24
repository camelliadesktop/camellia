// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! `camellia_network_applet` (F4) -- the panel's network status.
//!
//! F4a: one icon for the machine's connection (wired or Wi-Fi; online,
//! limited or offline by the platform's reachability check), and a popup
//! listing each interface with its addresses. Read-only.
//!
//! F4b (skeleton): with a Wi-Fi interface, the popup gains a Wi-Fi section
//! -- the toggle, nearby networks, connect and forget -- over wlancfg, the
//! controller held for one action at a time. A secured network not yet
//! saved needs the password dialog (f4 §4.3), which lands with F4b's NUC
//! work. Never shown on FEMU (no Wi-Fi).
//!
//! A static child of the panel, offered the interfaces state, reachability
//! and wlancfg's client protocols, and nothing else beyond the drawing set.
//! See //src/camellia/documentation/f4_network_applet.md.

camellia_l10n::catalogue!();

mod net;

use camellia_l10n::fl;
use camellia_network::wifi::{self, Click, ClientState, NetworkId, Row, Seen};
use camellia_network::wifi_client::{Action, Outcome};
use camellia_network::{Interface, Status};
use cosmic::app::{Core, Settings, Task};
use cosmic::iced::{Alignment, Length, Subscription, window};
use cosmic::widget::{button, column, container, divider, icon, mouse_area, row, text, toggler};
use cosmic::{Application, Element};
use fuchsia_inspect::Property;

/// The size the applet asks for at start-up; the panel's catalogue gives
/// the real slot.
const APPLET_WIDTH: f32 = 28.0;
const APPLET_HEIGHT: f32 = 36.0;

/// The popup's width, and its height's bounds (it scrolls past the cap).
const POPUP_WIDTH: u32 = 360;
const POPUP_MIN_HEIGHT: u32 = 120;
const POPUP_MAX_HEIGHT: u32 = 520;
/// Wi-Fi rows shown before the section scrolls with the rest.
const WIFI_ROWS_SHOWN: usize = 6;

/// The popup's height, arithmetically (E5's rule: a popup opens at a size
/// before its content is laid out): padding 2x12; the internet row 28 and a
/// divider; per interface a 24-pixel head and 20 per address; with Wi-Fi, a
/// divider, the header 32, 36 per row shown and the Rescan row 36; 12
/// between sections; clamped.
fn popup_height(address_counts: &[usize], wifi_rows: Option<usize>) -> u32 {
    let mut h = 24 + 28 + 1 + 12;
    for n in address_counts {
        h += 24 + 20 * *n as u32 + 8;
    }
    if let Some(rows) = wifi_rows {
        h += 1 + 12 + 32 + 36 * rows.min(WIFI_ROWS_SHOWN) as u32 + 36;
    }
    h.clamp(POPUP_MIN_HEIGHT, POPUP_MAX_HEIGHT)
}

/// `root/network_applet`: what a scenario waits on.
struct AppletInspect {
    status: fuchsia_inspect::StringProperty,
    primary: fuchsia_inspect::StringProperty,
    /// One line per interface: "name kind online addresses...".
    interfaces: fuchsia_inspect::StringProperty,
    popup_open: fuchsia_inspect::BoolProperty,
    wifi_shown: fuchsia_inspect::BoolProperty,
    _node: fuchsia_inspect::Node,
}

impl AppletInspect {
    fn new() -> AppletInspect {
        let node = fuchsia_inspect::component::inspector().root().create_child("network_applet");
        AppletInspect {
            status: node.create_string("status", ""),
            primary: node.create_string("primary", ""),
            interfaces: node.create_string("interfaces", ""),
            popup_open: node.create_bool("popup_open", false),
            wifi_shown: node.create_bool("wifi_shown", false),
            _node: node,
        }
    }
}

pub struct NetworkApplet {
    core: Core,
    interfaces: Vec<Interface>,
    /// The platform's reachability answer; `None` until it gives one.
    internet: Option<bool>,
    /// F4b: wlancfg's state, the latest scan and the saved networks.
    wifi_state: ClientState,
    seen: Vec<Seen>,
    saved: Vec<NetworkId>,
    /// F4b: the last Wi-Fi action's failure, shown under the section.
    wifi_error: Option<String>,
    popup: Option<window::Id>,
    height: f32,
    inspect: AppletInspect,
}

#[derive(Clone, Debug)]
pub enum Message {
    Net(net::Event),
    Toggle,
    PopupReady(u64),
    PopupClosed(window::Id),
    Resized(window::Id, f32),
    /// F4b.
    Wifi(Action),
    WifiDone(Result<Outcome, String>),
    RowClicked(Row),
}

impl NetworkApplet {
    fn status(&self) -> Status {
        camellia_network::status(&self.interfaces, self.internet)
    }

    fn wifi_shown(&self) -> bool {
        camellia_network::has_wifi(&self.interfaces)
    }

    fn icon_name(&self) -> &'static str {
        let primary = camellia_network::primary(&self.interfaces);
        let signal = wifi::connected_signal(&self.seen, &self.wifi_state);
        camellia_network::icon(primary.map(|p| p.kind), self.status(), signal)
    }

    fn publish(&self) {
        let status = self.status();
        self.inspect.status.set(status.name());
        let primary = camellia_network::primary(&self.interfaces);
        self.inspect
            .primary
            .set(&primary.map(|p| format!("{} {:?}", p.name, p.kind)).unwrap_or_default());
        let lines: Vec<String> = camellia_network::ordered(&self.interfaces)
            .into_iter()
            .map(|i| {
                let addrs: Vec<String> =
                    camellia_network::address_lines(i).into_iter().map(|l| l.text).collect();
                format!(
                    "{} {:?} {} {}",
                    i.name,
                    i.kind,
                    if i.online { "up" } else { "down" },
                    addrs.join(" ")
                )
            })
            .collect();
        self.inspect.interfaces.set(&lines.join("; "));
        self.inspect.wifi_shown.set(self.wifi_shown());
    }

    fn wifi_task(action: Action) -> Task<Message> {
        Task::perform(net::wifi(action), |r| cosmic::Action::App(Message::WifiDone(r)))
    }

    fn interface_rows(&self) -> Element<'_, Message> {
        let spacing = cosmic::theme::spacing();
        let mut list = column::with_capacity(self.interfaces.len()).spacing(spacing.space_xs);
        for i in camellia_network::ordered(&self.interfaces) {
            let mut addresses = column::with_capacity(i.addresses.len());
            for line in camellia_network::address_lines(i) {
                let t = text::caption(line.text);
                addresses = addresses.push(if line.dim { t.class(dim(0.6)) } else { t });
            }
            list = list.push(
                row![
                    icon::from_name(camellia_network::row_icon(i)).size(16),
                    column![
                        row![
                            text::body(i.name.clone()),
                            container(text::caption(camellia_network::describe(i)).class(dim(0.7)))
                                .width(Length::Fill)
                                .align_x(Alignment::End),
                        ]
                        .align_y(Alignment::Center),
                        addresses,
                    ]
                    .spacing(2),
                ]
                .spacing(spacing.space_s),
            );
        }
        if self.interfaces.is_empty() {
            list = list.push(text::body(fl!("no-interfaces")).class(dim(0.7)));
        }
        list.into()
    }

    /// F4b: the Wi-Fi section.
    fn wifi_section(&self) -> Element<'_, Message> {
        let spacing = cosmic::theme::spacing();
        let enabled = self.wifi_state.enabled.unwrap_or(false);
        let mut section = column![
            row![
                text::heading(fl!("wifi")),
                container(toggler(enabled).on_toggle(|on| Message::Wifi(Action::SetEnabled(on))))
                    .width(Length::Fill)
                    .align_x(Alignment::End),
            ]
            .align_y(Alignment::Center)
        ]
        .spacing(spacing.space_xxs);
        if enabled {
            for r in wifi::rows(&self.seen, &self.saved, &self.wifi_state) {
                let lock = if r.id.security.secured() {
                    "network-wireless-encrypted-symbolic"
                } else {
                    ""
                };
                let mut line =
                    row![icon::from_name(r.signal.icon()).size(16), text::body(r.id.name())]
                        .spacing(spacing.space_s)
                        .align_y(Alignment::Center);
                if !lock.is_empty() {
                    line = line.push(icon::from_name(lock).size(12));
                }
                line = line.push(
                    container(text::caption(r.label()).class(dim(0.7)))
                        .width(Length::Fill)
                        .align_x(Alignment::End),
                );
                let forget = matches!(r.state, wifi::RowState::Saved | wifi::RowState::Connected)
                    .then(|| Message::Wifi(Action::Forget(r.id.clone())));
                let mut area = mouse_area(
                    container(line).height(Length::Fixed(36.0)).center_y(Length::Fixed(36.0)),
                )
                .on_press(Message::RowClicked(r.clone()));
                // F4b: a saved network's menu is one item, so a right click
                // forgets it at once; the NUC verification may want a menu.
                if let Some(forget) = forget {
                    area = area.on_right_press(forget);
                }
                section = section.push(area);
            }
            section = section.push(
                container(button::text(fl!("rescan")).on_press(Message::Wifi(Action::Scan)))
                    .width(Length::Fill)
                    .align_x(Alignment::End),
            );
        }
        if let Some(e) = &self.wifi_error {
            section = section.push(text::caption(e.clone()).class(dim(0.7)));
        }
        section.into()
    }

    fn popup_content(&self) -> Element<'_, Message> {
        let spacing = cosmic::theme::spacing();
        let mut content = column![
            row![
                text::heading(fl!("internet")),
                container(text::body(self.status().label()))
                    .width(Length::Fill)
                    .align_x(Alignment::End),
            ]
            .align_y(Alignment::Center),
            divider::horizontal::default(),
            self.interface_rows(),
        ]
        .spacing(spacing.space_s);
        if self.wifi_shown() {
            content = content.push(divider::horizontal::default()).push(self.wifi_section());
        }
        cosmic::widget::scrollable(content).into()
    }
}

/// Text in the popup surface's colour at `alpha`.
fn dim(alpha: f32) -> cosmic::theme::Text {
    let theme = cosmic::theme::active();
    let on = theme.cosmic().background(theme.transparent).on;
    cosmic::theme::Text::Color(cosmic::iced::Color { a: alpha, ..cosmic::iced::Color::from(on) })
}

impl Application for NetworkApplet {
    type Executor = cosmic::executor::Default;
    type Flags = ();
    type Message = Message;
    const APP_ID: &'static str = "org.camelliadesktop.NetworkApplet";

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
        net::start();
        let applet = NetworkApplet {
            core,
            interfaces: Vec::new(),
            internet: None,
            wifi_state: ClientState::default(),
            seen: Vec::new(),
            saved: Vec::new(),
            wifi_error: None,
            popup: None,
            height: APPLET_HEIGHT,
            inspect: AppletInspect::new(),
        };
        applet.publish();
        (applet, Task::none())
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Net(net::Event::Interfaces(v)) => {
                self.interfaces = v;
                self.publish();
            }
            Message::Net(net::Event::Internet(b)) => {
                self.internet = Some(b);
                self.publish();
            }
            Message::Wifi(action) => {
                self.wifi_error = None;
                return Self::wifi_task(action);
            }
            Message::WifiDone(Ok(Outcome::Scanned { seen, saved, state })) => {
                self.seen = seen;
                self.saved = saved;
                if let Some(state) = state {
                    self.wifi_state = state;
                }
            }
            // A change: scan again, which also brings wlancfg's new state.
            Message::WifiDone(Ok(Outcome::Done)) => return Self::wifi_task(Action::Scan),
            Message::WifiDone(Err(e)) => {
                log::warn!("F4b: {e}");
                self.wifi_error = Some(fl!("wifi-failed"));
            }
            Message::RowClicked(r) => match wifi::click(&r) {
                Click::Connect(id) => return Self::wifi_task(Action::Connect(id)),
                Click::AskPassword(id) => {
                    // F4b on the NUC: the "Connect to <SSID>" dialog window
                    // (f4 §4.3, §8). Until then, said, not silently ignored.
                    log::info!("F4b: {} needs a password; the dialog is F4b's NUC work", id.name());
                    self.wifi_error = Some(fl!("needs-password", network = id.name().to_string()));
                }
                Click::Nothing => {}
            },
            Message::Toggle => {
                if let Some(id) = self.popup.take() {
                    self.inspect.popup_open.set(false);
                    return window::close(id);
                }
                let Some(id) = self.core.main_window_id() else { return Task::none() };
                let ready = cosmic::iced::runtime::window::run_with_handle(id, |handle| match handle.as_raw() {
                    cosmic::iced::runtime::window::raw_window_handle::RawWindowHandle::Fuchsia(f) => {
                        Some(f.view_ref_koid)
                    }
                    _ => None,
                })
                .map(|koid: Option<u64>| match koid {
                    Some(k) => cosmic::Action::App(Message::PopupReady(k)),
                    None => {
                        log::warn!("F4: the network applet's window handle is not a Fuchsia one");
                        cosmic::Action::None
                    }
                });
                // F4b: a fresh scan with every open, so the list is current.
                if self.wifi_shown() {
                    return Task::batch([ready, Self::wifi_task(Action::Scan)]);
                }
                return ready;
            }
            Message::PopupReady(koid) => {
                if self.popup.is_some() {
                    return Task::none();
                }
                let counts: Vec<usize> =
                    self.interfaces.iter().map(|i| i.addresses.len()).collect();
                let wifi_rows = self
                    .wifi_shown()
                    .then(|| wifi::rows(&self.seen, &self.saved, &self.wifi_state).len().max(1));
                let height = popup_height(&counts, wifi_rows);
                let positioner = winit_fuchsia_runtime::popup::Positioner {
                    offset_y: winit_fuchsia_runtime::popup::bar_menu_gap(),
                    ..winit_fuchsia_runtime::popup::Positioner::menu_under(
                        (0, 0, APPLET_WIDTH as u32, self.height as u32),
                        (POPUP_WIDTH, height),
                    )
                };
                if let Err(e) = winit_fuchsia_runtime::popup::open(koid, positioner) {
                    log::warn!("F4: the network applet's CreatePopup failed: {e}");
                    return Task::none();
                }
                let (id, spawn) = window::open(window::Settings {
                    size: cosmic::iced::Size::new(POPUP_WIDTH as f32, height as f32),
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
            Subscription::run(net::events).map(Message::Net),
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
            container(icon::from_name(self.icon_name()).size(16))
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

#[fuchsia::main(logging_tags = ["camellia", "camellia_network_applet"])]
async fn main() -> Result<(), anyhow::Error> {
    log::info!("camellia_network_applet starting");
    winit_fuchsia_runtime::bootstrap_as(winit_fuchsia_runtime::shell::SurfaceRole::ShellSurface)
        .await?;
    let settings = Settings::default()
        .resizable(Some(0.0))
        .size(cosmic::iced::Size::new(APPLET_WIDTH, APPLET_HEIGHT));
    cosmic::app::run::<NetworkApplet>(settings, ())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_popup_grows_with_its_rows_within_its_bounds() {
        assert_eq!(popup_height(&[], None), POPUP_MIN_HEIGHT, "nothing: the floor");
        let one = popup_height(&[2], None);
        assert_eq!(one, 24 + 28 + 1 + 12 + 24 + 40 + 8);
        assert!(popup_height(&[2], Some(3)) > one, "the Wi-Fi section adds rows");
        assert_eq!(
            popup_height(&[2], Some(40)),
            popup_height(&[2], Some(WIFI_ROWS_SHOWN)),
            "past six Wi-Fi rows the list scrolls, the popup does not grow"
        );
        assert_eq!(popup_height(&[9; 9], Some(6)), POPUP_MAX_HEIGHT, "capped; the rest scrolls");
    }
}
