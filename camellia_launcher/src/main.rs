// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! `camellia_launcher` (ROADMAP E4) -- the application launcher: a centred
//! list of every application in the library, filtered as you type.
//!
//! An ordinary libcosmic application and a **toggleable overlay shell
//! surface**: the window manager launches it from the `launcher` section of
//! the configuration, keeps it detached until asked, shows it on
//! `Mod+Return`, the dock's first button or the panel's Launcher row, and
//! dismisses it on `Escape`, an outside press or a workspace switch. While
//! it is shown the window manager forwards keys here (the shell keyboard
//! grab), which is how typing filters the list without the launcher ever
//! being *focused*. What it owns (design SS2):
//!
//! * **What is listed** -- the library (`camellia_apps`), minus hidden
//!   entries, filtered by case-insensitive substring over name and keywords.
//! * **The selection** -- Up/Down, wrapping; Enter or a click chooses.
//! * **What a choice means** -- a running application is activated (its
//!   topmost window), Settings is opened through G6's verb, anything else
//!   is launched; then the launcher hides itself.
//!
//! Its size is its own (`launcher.width/height`), reported once through
//! `SetShellSize`; the window manager centres it in the work area.

camellia_l10n::catalogue!();

mod settings;

use camellia_apps::{AppEntry, LaunchKind, Library, RunningWindow};
use camellia_l10n::fl;
use cosmic::app::{Core, Settings, Task};
use cosmic::iced::core::widget::Id;
use cosmic::iced::{Alignment, Length, Subscription};
use cosmic::widget::{container, icon, mouse_area, text};
use cosmic::{Application, Element};
use settings::LauncherSettings;
use winit_fuchsia_runtime::shell::{Request, ShellEvent, request};

const SURFACE_NAME: &str = "launcher";
const ROW_H: f32 = 44.0;
const ICON: u16 = 32;
const PADDING: u16 = 12;

fn query_id() -> Id {
    Id::new("camellia-launcher-query")
}

pub struct Launcher {
    core: Core,
    settings: LauncherSettings,
    library: Library,
    windows: Vec<RunningWindow>,
    query: String,
    /// Index into the *filtered* list.
    selected: usize,
    reported: Option<(f32, f32)>,
    shown: bool,
    /// A choice was made since the last show. Enter used to reach `choose`
    /// twice -- once through the field's `on_submit`, once through the
    /// window-level key listener -- and launched two instances; the listener
    /// is the one path now, and this latch makes a second choice impossible
    /// until the launcher is shown again, whatever the route.
    chose: bool,
}

#[derive(Clone, Debug)]
pub enum Message {
    Shell(ShellEvent),
    Library(Library),
    Settings(LauncherSettings),
    Query(String),
    Choose(usize),
    Submit,
    Up,
    Down,
}

impl Launcher {
    fn matches(&self) -> Vec<&AppEntry> {
        let mut entries = camellia_apps::filter(self.library.visible(), &self.query);
        entries.sort_by(|a, b| {
            a.name.to_lowercase().cmp(&b.name.to_lowercase()).then_with(|| a.id.cmp(&b.id))
        });
        entries
    }

    fn report_size(&mut self) {
        let size = (self.settings.width, self.settings.height);
        if self.reported == Some(size) {
            return;
        }
        match winit_fuchsia_runtime::shell::set_shell_size(size.0, size.1) {
            Ok(()) => self.reported = Some(size),
            Err(e) => log::warn!("E4: could not report the launcher's size: {e}"),
        }
    }

    fn choose(&mut self, index: usize) -> Task<Message> {
        if self.chose {
            return Task::none();
        }
        let Some(entry) = self.matches().get(index).copied().cloned() else { return Task::none() };
        self.chose = true;
        match camellia_apps::launch_kind(&entry, &self.windows) {
            LaunchKind::Activate(id) => {
                log::info!("E4: activating {} (window {id})", entry.id);
                if let Err(e) = request(Request::Activate { id }) {
                    log::warn!("E4: activate failed: {e}");
                }
            }
            LaunchKind::Launch(id) => {
                log::info!("E4: launching {id}");
                if let Err(e) = request(Request::Launch { id }) {
                    log::warn!("E4: launch failed: {e}");
                }
            }
            LaunchKind::Settings => {
                log::info!("E4: opening Settings");
                if let Err(e) = request(Request::OpenSettings) {
                    log::warn!("E4: OpenSettings failed: {e}");
                }
            }
            LaunchKind::Store => {
                log::info!("P5: opening the Store");
                if let Err(e) = request(Request::OpenStore) {
                    log::warn!("P5: OpenStore failed: {e}");
                }
            }
            LaunchKind::Monitor => {
                log::info!("M1: opening the System Monitor");
                if let Err(e) = request(Request::OpenMonitor) {
                    log::warn!("M1: OpenMonitor failed: {e}");
                }
            }
            LaunchKind::UnknownVerb(v) => log::warn!("E4: {}: unknown verb camellia:{v}", entry.id),
        }
        // Dismiss after a choice, by decision.
        if let Err(e) =
            request(Request::SetShellSurfaceVisible { name: SURFACE_NAME.into(), visible: false })
        {
            log::warn!("E4: could not hide the launcher: {e}");
        }
        Task::none()
    }

    fn row(&self, index: usize, entry: &AppEntry, selected: bool) -> Element<'_, Message> {
        let content = cosmic::widget::row::with_capacity(2)
            .push(match entry.icon_file_path() {
                // P1: the app's own icon, from its package (via the store).
                Some(path) => icon::from_path(path).icon().size(ICON),
                None => icon::from_name(entry.icon_name()).size(ICON).icon(),
            })
            .push(text::body(entry.name.clone()).width(Length::Fill))
            .spacing(12)
            .align_y(Alignment::Center);
        let cell = container(content)
            .padding([0, 10])
            .width(Length::Fill)
            .height(Length::Fixed(ROW_H))
            .align_y(Alignment::Center)
            .class(cosmic::style::Container::custom(move |theme| {
                let cosmic = theme.cosmic();
                let bg = if selected {
                    let mut a = cosmic::iced::Color::from(cosmic.accent_color());
                    a.a = 0.22;
                    Some(cosmic::iced::Background::Color(a))
                } else {
                    None
                };
                cosmic::iced::widget::container::Style {
                    background: bg,
                    border: cosmic::iced::Border {
                        radius: cosmic.corner_radii.radius_s.into(),
                        width: 0.0,
                        color: cosmic::iced::Color::TRANSPARENT,
                    },
                    ..Default::default()
                }
            }));
        mouse_area(cell).on_press(Message::Choose(index)).into()
    }
}

fn surface(settings: &LauncherSettings) -> cosmic::style::Container<'static> {
    let (radius, fill, border) = (settings.radius, settings.background, settings.border);
    cosmic::style::Container::custom(move |theme| {
        let cosmic = theme.cosmic();
        let surface = cosmic.background(theme.transparent);
        let colour = |c: [f32; 4]| cosmic::iced::Color::from_rgba(c[0], c[1], c[2], c[3]);
        cosmic::iced::widget::container::Style {
            icon_color: Some(cosmic::iced::Color::from(surface.on)),
            text_color: Some(cosmic::iced::Color::from(surface.on)),
            background: Some(cosmic::iced::Background::Color(
                fill.map(colour).unwrap_or_else(|| cosmic::iced::Color::from(surface.base)),
            )),
            border: cosmic::iced::Border {
                radius: radius.into(),
                width: 1.0,
                color: border
                    .map(colour)
                    .unwrap_or_else(|| cosmic::iced::Color::from(surface.divider)),
            },
            shadow: Default::default(),
            snap: true,
        }
    })
}

impl Application for Launcher {
    type Executor = cosmic::executor::Default;
    type Flags = ();
    type Message = Message;
    const APP_ID: &'static str = "org.camelliadesktop.Launcher";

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
        settings::start();
        camellia_apps::watch::start("E4");
        let mut launcher = Launcher {
            core,
            settings: LauncherSettings::default(),
            library: Library::default(),
            windows: Vec::new(),
            query: String::new(),
            selected: 0,
            reported: None,
            shown: false,
            chose: false,
        };
        launcher.report_size();
        (
            launcher,
            Task::future(async {
                for r in [Request::WatchWindows, Request::WatchShellVisible] {
                    if let Err(e) = request(r) {
                        log::warn!("E4: could not start a watch: {e}");
                    }
                }
                cosmic::Action::None
            }),
        )
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Shell(ShellEvent::Windows(windows)) => {
                self.windows = windows
                    .into_iter()
                    .map(|w| RunningWindow { id: w.id, app_id: w.app_id })
                    .collect();
            }
            Message::Shell(ShellEvent::ShellVisible(visible)) => {
                self.shown = visible;
                if visible {
                    // A fresh start every time: empty query, first row, and
                    // the field takes the keys the window manager forwards.
                    self.query.clear();
                    self.selected = 0;
                    self.chose = false;
                    return cosmic::widget::text_input::focus(query_id());
                }
            }
            Message::Shell(_) => {}
            Message::Library(lib) => {
                self.library = lib;
                // P1: an app's own icon where it is on disk.
                self.library.resolve_icons();
                self.selected = 0;
            }
            Message::Settings(s) => {
                self.settings = s;
                self.report_size();
            }
            Message::Query(q) => {
                self.query = q;
                self.selected = 0;
            }
            Message::Up => {
                let n = self.matches().len();
                if n > 0 {
                    self.selected = (self.selected + n - 1) % n;
                }
            }
            Message::Down => {
                let n = self.matches().len();
                if n > 0 {
                    self.selected = (self.selected + 1) % n;
                }
            }
            Message::Submit => return self.choose(self.selected),
            Message::Choose(i) => return self.choose(i),
        }
        Task::none()
    }

    fn subscription(&self) -> Subscription<Message> {
        use cosmic::iced::keyboard::key::Named;
        use cosmic::iced::keyboard::{Event as KeyEvent, Key};
        Subscription::batch([
            Subscription::run(winit_fuchsia_runtime::shell::events).map(Message::Shell),
            Subscription::run(camellia_apps::watch::events).map(Message::Library),
            Subscription::run(settings::events).map(Message::Settings),
            cosmic::iced::event::listen_with(|event, _, _| match event {
                cosmic::iced::Event::Keyboard(KeyEvent::KeyPressed { key, .. }) => match key {
                    Key::Named(Named::ArrowUp) => Some(Message::Up),
                    Key::Named(Named::ArrowDown) => Some(Message::Down),
                    Key::Named(Named::Enter) => Some(Message::Submit),
                    _ => None,
                },
                _ => None,
            }),
        ])
    }

    fn view(&self) -> Element<'_, Message> {
        let field = cosmic::widget::search_input(fl!("search"), &self.query)
            .id(query_id())
            .on_input(Message::Query)
            // No `on_submit`: Enter is handled once, by the window-level
            // listener in `subscription`, so it works whether or not the
            // field has focus.
            .width(Length::Fill);
        let matches = self.matches();
        let mut list = cosmic::widget::column::with_capacity(matches.len()).spacing(2);
        if matches.is_empty() {
            list = list.push(
                container(text::body(fl!("no-matches")))
                    .padding(PADDING)
                    .width(Length::Fill)
                    .align_x(Alignment::Center),
            );
        }
        for (i, entry) in matches.iter().enumerate() {
            list = list.push(self.row(i, entry, i == self.selected));
        }
        let body = cosmic::widget::column::with_capacity(2)
            .push(field)
            .push(cosmic::widget::scrollable(list).height(Length::Fill))
            .spacing(PADDING);
        container(body)
            .padding(PADDING)
            .width(Length::Fill)
            .height(Length::Fill)
            .class(surface(&self.settings))
            .into()
    }
}

#[fuchsia::main(logging_tags = ["camellia", "camellia_launcher"])]
async fn main() -> Result<(), anyhow::Error> {
    log::info!("camellia_launcher starting");
    winit_fuchsia_runtime::bootstrap_as(winit_fuchsia_runtime::shell::SurfaceRole::ShellSurface)
        .await?;
    let (width, height) = winit_fuchsia_runtime::initial_logical_size().unwrap_or((480.0, 520.0));
    let settings =
        Settings::default().size(cosmic::iced::Size::new(width.max(1.0), height.max(1.0)));
    cosmic::app::run::<Launcher>(settings, ())?;
    Ok(())
}
