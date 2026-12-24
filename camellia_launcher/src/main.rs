// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! `camellia_launcher` (E4, E4b) -- the application launcher: a floating
//! panel of icons, grouped by category and filtered as you type.
//!
//! An ordinary libcosmic application and a **toggleable overlay shell
//! surface**: the window manager launches it from the `launcher` section of
//! the configuration, keeps it detached until asked, shows it on
//! `Mod+Return`, the dock's first button or the panel's Launcher row, and
//! dismisses it on `Escape`, an outside press or a workspace switch. While
//! it is shown the window manager forwards keys here (the shell keyboard
//! grab), which is how typing filters the grid without the launcher ever
//! being *focused*. What it owns:
//!
//! * **What is listed** -- the library (`camellia_apps`), minus hidden
//!   entries: by category, or the results of a search.
//! * **The selection** -- the arrow keys; Enter or a click chooses. The grid
//!   scrolls to keep it in view (`grid.rs`).
//! * **What a choice means** -- a running application is activated (its
//!   topmost window), Settings is opened through G6's verb, anything else
//!   is launched; then the launcher hides itself.
//!
//! Its size is its own (`launcher.width/height`), reported once through
//! `SetShellSize`; the window manager centres it in the work area.
//! Design: documentation/e4b_launcher_grid.md.

camellia_l10n::catalogue!();

mod grid;
mod settings;

use camellia_apps::{AppEntry, Category, LaunchKind, Library, RunningWindow};
use camellia_l10n::fl;
use cosmic::app::{Core, Settings, Task};
use cosmic::iced::core::text::{Ellipsize, EllipsizeHeightLimit, Wrapping};
use cosmic::iced::core::widget::Id;
use cosmic::iced::widget::scrollable::{AbsoluteOffset, scroll_to};
use cosmic::iced::{Alignment, Background, Color, Length, Subscription};
use cosmic::widget::{button, column, container, icon, row, text, text_input};
use cosmic::{Application, Element};
use grid::{Move, Section};
use settings::LauncherSettings;
use winit_fuchsia_runtime::shell::{Request, ShellEvent, request};

const SURFACE_NAME: &str = "launcher";
const ICON: u16 = 64;
const PADDING: f32 = 16.0;
const GAP: f32 = 12.0;
const FIELD_H: f32 = 44.0;
const CATEGORIES_H: f32 = 32.0;
/// The mark under a running app's icon.
const DOT: f32 = 5.0;

fn query_id() -> Id {
    Id::new("camellia-launcher-query")
}

/// An id no widget has: focusing it takes the focus from the search field.
fn nobody_id() -> Id {
    Id::new("camellia-launcher-nobody")
}

fn grid_id() -> Id {
    Id::new("camellia-launcher-grid")
}

fn category_name(category: Category) -> String {
    match category {
        Category::Productivity => fl!("productivity"),
        Category::Media => fl!("media"),
        Category::Internet => fl!("internet"),
        Category::System => fl!("system"),
        Category::Utilities => fl!("utilities"),
    }
}

/// The apps under one heading; a search's results have none.
struct Group<'a> {
    heading: Option<Category>,
    apps: Vec<&'a AppEntry>,
}

pub struct Launcher {
    core: Core,
    settings: LauncherSettings,
    library: Library,
    windows: Vec<RunningWindow>,
    query: String,
    /// The one category shown; `None` is all of them.
    category: Option<Category>,
    /// Index into the apps shown, in reading order.
    selected: usize,
    /// How far down the grid is scrolled.
    offset: f32,
    reported: Option<(f32, f32)>,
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
    Move(Move),
    /// Show this category, or all of them.
    Category(Option<Category>),
    /// `Tab`: the next category, or the one before.
    CycleCategory(bool),
    Scrolled(f32),
}

impl Launcher {
    fn groups(&self) -> Vec<Group<'_>> {
        if !self.query.trim().is_empty() {
            let apps = camellia_apps::search(self.library.visible(), &self.query);
            return vec![Group { heading: None, apps }];
        }
        Category::ALL
            .into_iter()
            .filter(|c| self.category.is_none_or(|shown| shown == *c))
            .map(|c| Group {
                heading: Some(c),
                apps: camellia_apps::search(
                    self.library.visible().filter(|a| a.category() == c),
                    "",
                ),
            })
            .collect()
    }

    fn sections(&self) -> Vec<Section> {
        self.groups()
            .iter()
            .map(|g| Section { heading: g.heading.is_some(), apps: g.apps.len() })
            .collect()
    }

    fn columns(&self) -> usize {
        grid::columns(self.settings.width - 2.0 * PADDING)
    }

    /// What is left for the grid under the field and the categories.
    fn grid_height(&self) -> f32 {
        self.settings.height - 2.0 * PADDING - FIELD_H - CATEGORIES_H - 2.0 * GAP
    }

    fn scroll(&mut self, to: f32) -> Task<Message> {
        self.offset = to;
        scroll_to(grid_id(), AbsoluteOffset { x: None, y: Some(to) })
    }

    /// The first app, at the top.
    fn restart(&mut self) -> Task<Message> {
        self.selected = 0;
        self.scroll(0.0)
    }

    fn step(&mut self, to: Move) -> Task<Message> {
        let (sections, columns) = (self.sections(), self.columns());
        self.selected = grid::step(&sections, columns, self.selected, to);
        let height = self.grid_height();
        let reveal = grid::reveal(&sections, columns, self.selected, self.offset, height);
        let scroll = match reveal {
            Some(to) => self.scroll(to),
            None => Task::none(),
        };
        // The field has the key too: its caret stays after what is typed.
        Task::batch([scroll, text_input::move_cursor_to_end(query_id())])
    }

    fn show(&mut self, category: Option<Category>) -> Task<Message> {
        self.category = category;
        self.query.clear();
        // The click took the keyboard from the field.
        Task::batch([self.restart(), text_input::focus(query_id())])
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
        let chosen = self.groups().into_iter().flat_map(|g| g.apps).nth(index).cloned();
        let Some(entry) = chosen else { return Task::none() };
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

    fn tile(&self, index: usize, entry: &AppEntry) -> Element<'_, Message> {
        let selected = index == self.selected;
        let running = self.windows.iter().any(|w| w.app_id == entry.id);
        let picture = match entry.icon_file_path() {
            // P1: the app's own icon, from its package (via the store).
            Some(path) => icon::from_path(path).icon().size(ICON),
            None => icon::from_name(entry.icon_name()).size(ICON).icon(),
        };
        let dot = container(cosmic::widget::Space::new().width(DOT).height(DOT)).class(
            cosmic::style::Container::custom(move |theme| cosmic::iced::widget::container::Style {
                background: running
                    .then(|| Background::Color(theme.cosmic().accent_color().into())),
                border: cosmic::iced::Border { radius: (DOT / 2.0).into(), ..Default::default() },
                ..Default::default()
            }),
        );
        let name = text::body(entry.name.clone())
            .width(Length::Fill)
            .align_x(Alignment::Center)
            .wrapping(Wrapping::WordOrGlyph)
            .ellipsize(Ellipsize::End(EllipsizeHeightLimit::Lines(2)));
        let content = column::with_capacity(3)
            .push(picture)
            .push(container(dot).padding([2, 0]))
            .push(name)
            .align_x(Alignment::Center)
            .width(Length::Fill);
        // Selected is the accent, under the pointer a wash of the text colour.
        let look = move |wash: f32| {
            move |theme: &cosmic::Theme| {
                let cosmic = theme.cosmic();
                let on = Color::from(cosmic.background(theme.transparent).on);
                let fill = if selected {
                    Color { a: 0.22, ..Color::from(cosmic.accent_color()) }
                } else {
                    Color { a: wash, ..on }
                };
                button::Style {
                    background: Some(Background::Color(fill)),
                    border_radius: cosmic.corner_radii.radius_m.into(),
                    text_color: Some(on),
                    icon_color: Some(on),
                    ..button::Style::new()
                }
            }
        };
        button::custom(content)
            .padding([6, 4])
            .width(Length::Fixed(grid::TILE_W))
            .height(Length::Fixed(grid::TILE_H))
            .class(cosmic::theme::Button::Custom {
                active: Box::new(move |_, theme| look(0.0)(theme)),
                disabled: Box::new(look(0.0)),
                hovered: Box::new(move |_, theme| look(0.06)(theme)),
                pressed: Box::new(move |_, theme| look(0.12)(theme)),
            })
            .on_press(Message::Choose(index))
            .into()
    }

    fn categories(&self) -> Element<'_, Message> {
        let chosen = self.query.trim().is_empty().then_some(self.category);
        let mut buttons = row::with_capacity(1 + Category::ALL.len()).spacing(8);
        for category in std::iter::once(None).chain(Category::ALL.into_iter().map(Some)) {
            let name = category.map_or_else(|| fl!("all"), category_name);
            let one =
                if chosen == Some(category) { button::suggested(name) } else { button::text(name) };
            buttons = buttons.push(one.on_press(Message::Category(category)));
        }
        container(buttons).height(Length::Fixed(CATEGORIES_H)).into()
    }

    /// Every heading, line and row is as tall as `grid.rs` takes it to be.
    fn grid(&self) -> Element<'_, Message> {
        let line = |content, height| {
            container(content)
                .padding([0, 8])
                .width(Length::Fill)
                .height(Length::Fixed(height))
                .align_y(Alignment::Center)
        };
        let mut all = column::with_capacity(16).width(Length::Fill);
        let mut index = 0;
        for group in self.groups() {
            if let Some(category) = group.heading {
                all = all.push(line(text::heading(category_name(category)), grid::HEADING_H));
            }
            if group.apps.is_empty() {
                let none = if group.heading.is_some() { fl!("empty") } else { fl!("no-matches") };
                all = all.push(line(text::body(none), grid::EMPTY_H));
            }
            for apps in group.apps.chunks(self.columns()) {
                let mut tiles = row::with_capacity(apps.len());
                for app in apps {
                    tiles = tiles.push(self.tile(index, app));
                    index += 1;
                }
                all = all.push(tiles);
            }
        }
        cosmic::widget::scrollable(all)
            .id(grid_id())
            .on_scroll(|view| Message::Scrolled(view.absolute_offset().y))
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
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
        // `Tab` is the categories', and focus on a button would take Enter.
        core.set_keyboard_nav(false);
        settings::start();
        camellia_apps::watch::start("E4");
        let mut launcher = Launcher {
            core,
            settings: LauncherSettings::default(),
            library: Library::default(),
            windows: Vec::new(),
            query: String::new(),
            category: None,
            selected: 0,
            offset: 0.0,
            reported: None,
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
                if !visible {
                    // Hidden is only off the screen: a focused field would go
                    // on drawing its caret.
                    return text_input::focus(nobody_id());
                }
                // A fresh start every time: every category, an empty query,
                // the first app, and the field takes the keys the window
                // manager forwards.
                self.chose = false;
                return self.show(None);
            }
            Message::Shell(_) => {}
            Message::Library(lib) => {
                self.library = lib;
                // P1: an app's own icon where it is on disk.
                self.library.resolve_icons();
                return self.restart();
            }
            Message::Settings(s) => {
                self.settings = s;
                self.report_size();
            }
            Message::Query(q) => {
                self.query = q;
                return self.restart();
            }
            Message::Move(to) => return self.step(to),
            Message::Category(category) => return self.show(category),
            Message::CycleCategory(back) => {
                return self.show(Category::cycle(self.category, back));
            }
            Message::Scrolled(offset) => self.offset = offset,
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
                cosmic::iced::Event::Keyboard(KeyEvent::KeyPressed { key, modifiers, .. }) => {
                    // With a modifier an arrow is the field's: select, or
                    // move by a word.
                    let arrow = |to| modifiers.is_empty().then_some(Message::Move(to));
                    match key {
                        Key::Named(Named::ArrowLeft) => arrow(Move::Left),
                        Key::Named(Named::ArrowRight) => arrow(Move::Right),
                        Key::Named(Named::ArrowUp) => arrow(Move::Up),
                        Key::Named(Named::ArrowDown) => arrow(Move::Down),
                        Key::Named(Named::Tab) => Some(Message::CycleCategory(modifiers.shift())),
                        Key::Named(Named::Enter) => Some(Message::Submit),
                        _ => None,
                    }
                }
                _ => None,
            }),
        ])
    }

    fn view(&self) -> Element<'_, Message> {
        let field = cosmic::widget::search_input(fl!("search"), &self.query)
            .id(query_id())
            .on_input(Message::Query)
            .size(16)
            // No `on_submit`: Enter is handled once, by the window-level
            // listener in `subscription`, so it works whether or not the
            // field has focus.
            .width(Length::Fill);
        let body = column::with_capacity(3)
            .push(container(field).height(Length::Fixed(FIELD_H)).align_y(Alignment::Center))
            .push(self.categories())
            .push(self.grid())
            .spacing(GAP);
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
    let (width, height) = winit_fuchsia_runtime::initial_logical_size().unwrap_or((720.0, 520.0));
    let settings = Settings::default()
        .resizable(Some(0.0))
        .size(cosmic::iced::Size::new(width.max(1.0), height.max(1.0)));
    cosmic::app::run::<Launcher>(settings, ())?;
    Ok(())
}
