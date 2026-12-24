// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Camellia Browser: a small web browser on Chromium's WebEngine
//! (documentation/br1_camellia_browser.md).
//!
//! A libcosmic toolbar (back, forward, reload / stop, the address bar) over
//! the page, which is Chromium's view embedded as the window's interactive
//! child viewport. The page takes the pointer through the runtime's
//! re-injection and the keyboard when it was last clicked (`Ctrl+L` / `F6`
//! give it back to the address bar).

camellia_l10n::catalogue!();

mod address;
mod engine;
mod inspect;

use anyhow::Result;
use camellia_app_text::permission_title;
use camellia_browser_config::Config;
use camellia_l10n::fl;
use cosmic::app::{Core, Settings, Task};
use cosmic::iced::{Alignment, Color, Length, Rectangle, Size, Subscription};
use cosmic::widget::{Id, button, column, container, icon, row, text, text_input};
use cosmic::{Application, ApplicationExt, Element};
use std::sync::atomic::{AtomicU32, Ordering};
use winit_fuchsia_runtime::shell::ShellEvent;

/// The launcher's name for this build (app.ron / gpu_app.ron), in the
/// window's title and the notices.
#[cfg(not(feature = "cpu_gpu"))]
const APP_NAME: &str = "Demo: Camellia Browser";
#[cfg(feature = "cpu_gpu")]
const APP_NAME: &str = "Demo: Camellia Browser (GPU)";

fn page_area_id() -> Id {
    Id::new("camellia-browser-page")
}

fn address_id() -> Id {
    Id::new("camellia-browser-address")
}

fn address_box_id() -> Id {
    Id::new("camellia-browser-address-box")
}

/// BR9: where the pointer last was over the window (logical, `f32` bits),
/// so a right press can be told apart: on the address bar it opens its
/// menu, elsewhere on libcosmic's header its window menu (nothing on
/// Camellia).
/// NaN until the first `CursorMoved`: a press with no position is taken as
/// the address bar's, as before BR9.
static POINTER_X: AtomicU32 = AtomicU32::new(0x7fc0_0000);
static POINTER_Y: AtomicU32 = AtomicU32::new(0x7fc0_0000);

/// An id no widget has: focusing it unfocuses the address bar.
fn nobody_id() -> Id {
    Id::new("camellia-browser-nobody")
}

#[derive(Clone, Debug)]
enum Message {
    AddressChanged(String),
    AddressFocused,
    /// BR6 (#3): the address bar lost focus; an edit not submitted is
    /// dropped.
    AddressUnfocused,
    Submit,
    Back,
    Forward,
    ReloadOrStop,
    Reload,
    FocusAddress,
    Engine(engine::Event),
    Shell(ShellEvent),
    /// A press the toolbar received (anywhere outside the page, or on the
    /// page while a menu covers it). `menu`: it opened the address bar's
    /// context menu (a right press the field captured).
    ToolkitPressed {
        menu: bool,
        /// Where (logical): see `address_bounds`.
        x: f32,
        y: f32,
    },
    /// BR9: the address bar, in libcosmic's header.
    AddressBounds(Option<Rectangle>),
    PageBounds(Option<Rectangle>),
    WindowResized,
    /// BR8: fallback timeout so "Clear browsing data and quit" closes even if
    /// the engine is wedged in `load_url` (the marker file still covers data).
    QuitTimeout,
    /// BR3: the browser menu (the toolbar's last button).
    ToggleAppMenu,
    CloseAppMenu,
    /// BR3: remove the profile (site data, caches) at the next start, and
    /// quit; cookies end with the browser anyway.
    ClearBrowsingData,
}

struct Browser {
    core: Core,
    search_url: String,
    /// What the address bar shows.
    address: String,
    /// The user is typing in the address bar: a navigation does not replace
    /// their text.
    editing: bool,
    /// BR9: the address bar has the keyboard: it shows the address (to
    /// edit), else the page's title.
    address_focused: bool,
    /// BR9: the page's title, sanitized: the address bar shows it after the
    /// site while it is not focused (`address::bar_title`).
    page_title: String,
    can_go_back: bool,
    can_go_forward: bool,
    loading: bool,
    /// Whether the page has the keyboard (the runtime's key sink is set).
    page_keyboard: bool,
    /// BR2: the address bar's menu is open over the page.
    context_menu: bool,
    /// BR3: the browser menu is open over the page.
    app_menu: bool,
    /// BR9: the address bar's bounds (logical): a captured right press
    /// outside it is the header's, not the address bar's menu.
    address_bounds: Option<Rectangle>,
    /// BR2: what the runtime was last told: while either menu is open the
    /// page gets no pointer input, so a click on the menu is the menu's.
    page_covered: bool,
    /// BR3: the page's URL and whether the engine shows its error page,
    /// for the connection badge.
    page_url: String,
    /// BR8: a navigation was submitted from the address bar and has not yet
    /// committed; while true the badge stays Neutral so the previous page's
    /// padlock is never shown beside the newly typed URL.
    pending_navigation: bool,
    error_page: bool,
    /// Why the page is not shown, or why the last address was refused.
    notice: Option<String>,
    /// HiDPI: the last page scale sent to the engine.
    last_scale: f32,
    /// BR8: "Clear browsing data and quit" is in flight; triggers a 2 s
    /// fallback close timer in `subscription()`.
    quitting: bool,
    /// BR6 (#7): browsing data asked to be cleared could not be; it is
    /// tried again at the next start.
    clear_failed: bool,
}

impl Browser {
    fn handle(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::AddressChanged(v) => {
                self.address = v;
                self.editing = true;
            }
            Message::AddressFocused => {
                // BR9: the title gives way to the address, all of it
                // selected: `select_on_focus` selected the title.
                self.address_focused = true;
                return Task::batch([
                    self.set_page_keyboard(false),
                    cosmic::widget::text_input::select_all(address_id()),
                ]);
            }
            Message::AddressUnfocused => {
                self.address_focused = false;
                self.drop_edit();
            }
            Message::Submit => {
                if let Some(url) = address::resolve(&self.address, &self.search_url) {
                    self.editing = false;
                    self.pending_navigation = true;
                    self.notice = None;
                    self.address = address::display(&url);
                    inspect::security(self.security());
                    engine::send(engine::Command::Load(url));
                    // As in any browser: after Enter, typing goes to the page.
                    return self.set_page_keyboard(true);
                }
            }
            Message::Back => {
                engine::send(engine::Command::Back);
            }
            Message::Forward => {
                engine::send(engine::Command::Forward);
            }
            Message::ReloadOrStop => {
                engine::send(if self.loading {
                    engine::Command::Stop
                } else {
                    engine::Command::Reload
                });
            }
            Message::Reload => {
                engine::send(engine::Command::Reload);
            }
            Message::FocusAddress => return self.focus_address(),
            Message::Engine(event) => match event {
                engine::Event::Ready => return measure_page_area(),
                engine::Event::Navigation(nav) => {
                    let mut tasks = Vec::new();
                    if let Some(url) = nav.url {
                        // BR6 (#6): a network page's origin only.
                        inspect::url(&address::redacted(&url));
                        // BR9: a new page's title comes with it, or later.
                        if url != self.page_url && nav.title.is_none() {
                            self.page_title.clear();
                        }
                        self.page_url = url.clone();
                        self.pending_navigation = false;
                        self.notice = None;
                        if !self.editing {
                            self.address = address::display(&url);
                        }
                    }
                    if let Some(title) = nav.title {
                        // BR6 (#6): a network page's title is the user's.
                        let local = address::is_local_page(&self.page_url);
                        inspect::title(if local { &title } else { "" });
                        tasks.push(self.set_title(&title));
                    }
                    if let Some(v) = nav.can_go_back {
                        self.can_go_back = v;
                    }
                    if let Some(v) = nav.can_go_forward {
                        self.can_go_forward = v;
                    }
                    if let Some(loaded) = nav.loaded {
                        inspect::loaded(loaded);
                        self.loading = !loaded;
                    }
                    // BR3: the engine's own error page is blank; say why
                    // (an unreachable site, or a certificate it refused:
                    // there is no way past one).
                    if let Some(error_page) = nav.error_page {
                        self.error_page = error_page;
                        if error_page {
                            self.notice = Some(fl!("load-failed"));
                        } else if self.notice.as_deref() == Some(fl!("load-failed").as_str()) {
                            self.notice = None;
                        }
                    }
                    inspect::security(self.security());
                    return Task::batch(tasks);
                }
                engine::Event::NotAllowed => {
                    self.loading = false;
                    self.notice = Some(fl!(
                        "pages-not-allowed",
                        app = APP_NAME,
                        permission = permission_title("web.content", "Show web pages")
                    ));
                }
                // BR8: no engine without the network (see the event).
                engine::Event::NetworkNotAllowed => {
                    self.loading = false;
                    self.notice = Some(fl!(
                        "network-not-allowed",
                        app = APP_NAME,
                        permission = permission_title("network", "Connect to the internet")
                    ));
                }
                // BR6 (#7): said in the browser menu, beside the item: a
                // notice would be gone with the first page.
                engine::Event::ClearFailed => self.clear_failed = true,
                engine::Event::ClearedAndReadyToQuit => {
                    self.quitting = false;
                    return Task::done(cosmic::Action::Cosmic(cosmic::app::Action::Close));
                }
                engine::Event::LoadFailed(why) | engine::Event::Failed(why) => {
                    self.loading = false;
                    // BR8: keep `pending_navigation` as-is so a failed load
                    // never pairs the newly typed address with the previous
                    // page's padlock; publish the neutral badge.
                    inspect::security(self.security());
                    self.notice = Some(why);
                }
            },
            Message::Shell(ShellEvent::ChildViewportPressed { name }) if name == engine::PAGE => {
                return self.set_page_keyboard(true);
            }
            Message::Shell(_) => {}
            Message::ToolkitPressed { menu, x, y } => {
                // Until measured, or before the pointer has moved, as before BR9.
                let menu = menu
                    && self
                        .address_bounds
                        .filter(|_| !x.is_nan() && !y.is_nan())
                        .is_none_or(|b| b.contains(cosmic::iced::Point::new(x, y)));
                // BR2: the address bar's menu is drawn over the page, so
                // while it is open the page's clicks are the menu's. Any
                // other press closes it (an item, outside it, a right press
                // elsewhere); Escape does not close libcosmic's in-window
                // menu, so it does not uncover either.
                self.context_menu = menu;
                self.sync_covered();
                let release = self.set_page_keyboard(false);
                // BR9: the menu's Cut, Copy and Paste act on the field's
                // text and selection: the address, all of it selected, with
                // the field focused (it may have shown the title).
                if menu && !self.address_focused {
                    return Task::batch([release, self.focus_address()]);
                }
                return release;
            }
            Message::ToggleAppMenu => {
                self.app_menu = !self.app_menu;
                self.sync_covered();
            }
            Message::CloseAppMenu => {
                self.app_menu = false;
                self.sync_covered();
            }
            Message::ClearBrowsingData => {
                self.app_menu = false;
                self.sync_covered();
                match engine::clear_browsing_data_at_next_start() {
                    // BR8: drop the frame/context and remove `/data/web`
                    // before quitting (keeping the marker as crash fallback).
                    // If the engine is already stopped, close immediately.
                    Ok(()) => {
                        if !engine::send(engine::Command::ClearAndShutdown) {
                            return Task::done(cosmic::Action::Cosmic(cosmic::app::Action::Close));
                        }
                        self.quitting = true;
                    }
                    Err(e) => {
                        log::warn!("could not mark the browsing data to be cleared: {e}");
                        self.notice = Some(fl!("cannot-clear"));
                    }
                }
            }
            Message::PageBounds(Some(b)) => {
                // HiDPI: `engine::start` already sent the initial scale; only
                // resend if `ui_scale()` changed since start.
                let scale = engine::page_scale(winit_fuchsia_runtime::ui_scale());
                if (scale - self.last_scale).abs() > f32::EPSILON {
                    self.last_scale = scale;
                    inspect::page_scale(scale);
                    engine::send(engine::Command::PageScale(scale));
                }
                if b.width >= 2.0 && b.height >= 2.0 {
                    winit_fuchsia_runtime::shell::place_child_viewport(
                        engine::PAGE,
                        b.x,
                        b.y,
                        b.width,
                        b.height,
                    );
                }
            }
            Message::PageBounds(None) => {}
            Message::AddressBounds(b) => self.address_bounds = b,
            Message::WindowResized => return measure_page_area(),
            Message::QuitTimeout => {
                self.quitting = false;
                return Task::done(cosmic::Action::Cosmic(cosmic::app::Action::Close));
            }
        }
        Task::none()
    }

    fn set_page_keyboard(&mut self, on: bool) -> Task<Message> {
        if self.page_keyboard == on {
            return Task::none();
        }
        self.page_keyboard = on;
        inspect::page_keyboard(on);
        if on {
            // BR6 (#3): the page took the keyboard (a click in it goes
            // straight to the page, so the address bar never sees one).
            self.drop_edit();
            self.address_focused = false;
        } else {
            // BR6 (#8): the keys the page holds are gone for it.
            engine::release_page_keys();
        }
        winit_fuchsia_runtime::key_sink::set_key_sink(on.then(engine::page_key_sink));
        if on {
            // The address bar's caret would otherwise keep blinking over
            // keys that go to the page.
            cosmic::widget::text_input::focus(nobody_id())
        } else {
            Task::none()
        }
    }

    /// BR2: tell the runtime whether the page is covered by a menu, or
    /// (BR6, #4) by a notice, which is opaque: the page under it takes no
    /// input it cannot be seen to take.
    fn sync_covered(&mut self) {
        let covered = self.context_menu || self.app_menu || self.notice.is_some();
        if self.page_covered != covered {
            self.page_covered = covered;
            inspect::page_covered(covered);
            winit_fuchsia_runtime::shell::set_child_viewport_covered(engine::PAGE, covered);
        }
    }

    /// What tests read of the shown state (the notice, the field's length).
    fn publish(&self) {
        inspect::address_chars(self.address.chars().count());
        inspect::address_shows_title(self.shows_title());
        inspect::notice(self.notice.as_deref().unwrap_or(""));
    }

    /// BR6 (#3): an edit left without Enter is dropped: the bar shows the
    /// page's address again, and its badge.
    fn drop_edit(&mut self) {
        if self.editing {
            self.editing = false;
            if !self.page_url.is_empty() {
                self.address = address::display(&self.page_url);
            }
        }
    }

    /// BR9: unfocused, the bar shows the page's site and title; focused,
    /// while an edit is kept, or while a navigation from it has not
    /// committed (the site would still be the last page's), the address.
    fn shows_title(&self) -> bool {
        !(self.address_focused
            || self.editing
            || self.pending_navigation
            || address::bar_title(&self.page_url, &self.page_title).is_empty())
    }

    /// BR3/BR8: the address bar's connection badge for the page shown.
    fn security(&self) -> address::Security {
        address::effective_security(&self.page_url, self.error_page, self.pending_navigation)
    }

    fn focus_address(&mut self) -> Task<Message> {
        // BR9: the address in place of the title before it is selected (a
        // focus asked for may not report `on_focus`).
        self.address_focused = true;
        let release = self.set_page_keyboard(false);
        Task::batch([
            release,
            cosmic::widget::text_input::focus(address_id()),
            cosmic::widget::text_input::select_all(address_id()),
        ])
    }

    fn set_title(&mut self, title: &str) -> Task<Message> {
        // BR6 (#11) / BR8: sanitized with the runtime's shared filter (capped
        // to 256 UTF-8 bytes so adding `— APP_NAME` fits FIDL's 512-byte
        // bound) and wrapped in a bidi isolate so RTL page titles never
        // reorder the app-name suffix.
        let clean = winit_fuchsia_runtime::sanitize_title(title, 256);
        let title = address::format_window_title(&clean, APP_NAME);
        self.page_title = clean;
        // The header libcosmic draws shows the header title; the window
        // manager's list (and the dock) the window title. Both are the page's.
        self.set_header_title(title.clone());
        match self.core.main_window_id() {
            Some(id) => self.set_window_title(title, id),
            None => Task::none(),
        }
    }
}

impl Application for Browser {
    type Executor = cosmic::executor::Default;
    type Flags = Config;
    type Message = Message;

    const APP_ID: &'static str = "org.camelliadesktop.Browser";

    fn core(&self) -> &Core {
        &self.core
    }

    fn core_mut(&mut self) -> &mut Core {
        &mut self.core
    }

    fn init(mut core: Core, config: Config) -> (Self, Task<Message>) {
        core.set_header_title(APP_NAME.to_string());
        // BR2: the page is under the window, seen through the page slot, so
        // nothing may paint the slot: no content container (its background
        // spans the window). BR9: libcosmic draws the header (rounded, as
        // it does for an app without one), which holds the toolbar
        // (`header_*`), and the status bar (`footer`), which rounds the
        // bottom; no gutter round the footer, which would
        // be see-through without a content container.
        core.window.content_container = false;
        core.window.border_padding = Some(0);
        inspect::init();
        let home = address::resolve(&config.home_url, &config.search_url)
            .unwrap_or_else(|| "about:blank".to_string());
        let initial_scale = engine::page_scale(winit_fuchsia_runtime::ui_scale());
        let theme_now = cosmic::theme::active();
        let initial_dark = theme_now.theme_type.is_dark();
        engine::start(home.clone(), initial_scale, initial_dark, window_colour(theme_now.cosmic()));
        let app = Self {
            core,
            search_url: config.search_url,
            address: address::display(&home),
            editing: false,
            address_focused: true,
            page_title: String::new(),
            can_go_back: false,
            can_go_forward: false,
            loading: true,
            page_keyboard: false,
            context_menu: false,
            app_menu: false,
            address_bounds: None,
            page_covered: false,
            page_url: String::new(),
            pending_navigation: false,
            error_page: false,
            notice: None,
            last_scale: initial_scale,
            quitting: false,
            clear_failed: false,
        };
        (app, Task::batch([measure_page_area(), cosmic::widget::text_input::focus(address_id())]))
    }

    /// BR2: nothing clears the window to a colour (libcosmic does when
    /// maximized), or the page under it would be hidden.
    fn style(&self) -> Option<cosmic::iced::theme::Style> {
        let theme = cosmic::theme::active();
        let cosmic = theme.cosmic();
        Some(cosmic::iced::theme::Style {
            background_color: Color::TRANSPARENT,
            icon_color: cosmic.on_bg_color().into(),
            text_color: cosmic.on_bg_color().into(),
        })
    }

    /// BR8: the page's `prefers-color-scheme` follows Camellia's mode. On
    /// Camellia a theme change arrives as `CamelliaTheme`, which libcosmic
    /// turns into `system_theme_update`; `system_theme_mode_update` belongs
    /// to the cosmic-config mode feed, which is off here (G3a).
    fn system_theme_update(
        &mut self,
        _keys: &[&'static str],
        new_theme: &cosmic::cosmic_theme::Theme,
    ) -> Task<Message> {
        engine::send(engine::Command::Theme {
            dark: new_theme.is_dark,
            backdrop: window_colour(new_theme),
        });
        Task::none()
    }

    fn subscription(&self) -> Subscription<Message> {
        let mut subs = vec![
            Subscription::run(engine::events).map(Message::Engine),
            Subscription::run(winit_fuchsia_runtime::shell::events).map(Message::Shell),
            cosmic::iced::event::listen_with(|event, status, _| {
                use cosmic::iced::keyboard::key::Named;
                use cosmic::iced::keyboard::{self, Key};
                match event {
                    cosmic::iced::Event::Window(cosmic::iced::window::Event::Resized(_)) => {
                        Some(Message::WindowResized)
                    }
                    cosmic::iced::Event::Mouse(cosmic::iced::mouse::Event::CursorMoved {
                        position,
                    }) => {
                        POINTER_X.store(position.x.to_bits(), Ordering::Relaxed);
                        POINTER_Y.store(position.y.to_bits(), Ordering::Relaxed);
                        None
                    }
                    cosmic::iced::Event::Mouse(cosmic::iced::mouse::Event::ButtonPressed(
                        button,
                    )) => {
                        // Only the address bar captures a right press: it
                        // opens its context menu.
                        // BR9: libcosmic's header captures one too (its
                        // window menu), outside the address bar.
                        let x = f32::from_bits(POINTER_X.load(Ordering::Relaxed));
                        let y = f32::from_bits(POINTER_Y.load(Ordering::Relaxed));
                        let menu = button == cosmic::iced::mouse::Button::Right
                            && status == cosmic::iced::event::Status::Captured;
                        Some(Message::ToolkitPressed { menu, x, y })
                    }
                    cosmic::iced::Event::Keyboard(keyboard::Event::KeyPressed {
                        key,
                        modifiers,
                        ..
                    }) => match key {
                        Key::Named(Named::F6) => Some(Message::FocusAddress),
                        Key::Named(Named::F5) => Some(Message::Reload),
                        Key::Character(c)
                            if modifiers.control() && c.as_str().eq_ignore_ascii_case("l") =>
                        {
                            Some(Message::FocusAddress)
                        }
                        _ => None,
                    },
                    _ => None,
                }
            }),
        ];
        if self.quitting {
            subs.push(
                cosmic::iced::time::every(std::time::Duration::from_secs(2))
                    .map(|_| Message::QuitTimeout),
            );
        }
        Subscription::batch(subs)
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        let task = self.handle(message);
        // BR6 (#4): whatever changed, the page is covered while a menu or a
        // notice is over it, and a notice takes the keyboard back.
        self.sync_covered();
        if self.notice.is_some() {
            return Task::batch([task, self.set_page_keyboard(false)]);
        }
        task
    }

    /// BR9: a thin status bar, libcosmic's footer: it rounds the window's
    /// bottom corners, which the page cannot (a child view is a rectangle,
    /// and Flatland clips only to rectangles), so the page ends above them.
    /// It is at least the corner radius tall, and says when a page loads.
    fn footer(&self) -> Option<Element<'_, Message>> {
        let sharp = self.core.window.sharp_corners;
        let radius = window_corner_radius(cosmic::theme::active().cosmic());
        let status =
            if self.loading && self.notice.is_none() { fl!("loading") } else { String::new() };
        let spacing = cosmic::theme::spacing();
        Some(
            container(text::caption(status))
                .width(Length::Fill)
                .height(Length::Fixed(radius.max(20.0)))
                .padding([0, spacing.space_s])
                .align_y(Alignment::Center)
                .class(cosmic::theme::Container::custom(move |theme| {
                    let bg = theme.cosmic().background(theme.transparent);
                    let r = if sharp { 0.0 } else { radius };
                    container::Style {
                        background: Some(Color::from(bg.base).into()),
                        icon_color: Some(Color::from(bg.on)),
                        text_color: Some(Color::from(bg.on)),
                        border: cosmic::iced::Border {
                            radius: [0.0, 0.0, r, r].into(),
                            ..Default::default()
                        },
                        ..Default::default()
                    }
                }))
                .into(),
        )
    }

    /// BR9: the toolbar is libcosmic's header: back, forward and reload at
    /// its start, the address bar in its centre, the browser menu at its end
    /// (before the window controls). One header, one background: two rows
    /// (a header, then a toolbar) leave a see-through row between them at a
    /// fractional scale, where the header's 47 px are not whole pixels. The
    /// page's title is the window's (`set_title`): the dock and the window
    /// list show it.
    fn header_start(&self) -> Vec<Element<'_, Message>> {
        let nav_button = |name: &'static str, enabled: bool, message: Message| {
            button::icon(icon::from_name(name).size(16))
                .on_press_maybe(enabled.then_some(message))
                .into()
        };
        let reload_icon =
            if self.loading { "process-stop-symbolic" } else { "view-refresh-symbolic" };
        vec![
            nav_button("go-previous-symbolic", self.can_go_back, Message::Back),
            nav_button("go-next-symbolic", self.can_go_forward, Message::Forward),
            nav_button(reload_icon, true, Message::ReloadOrStop),
        ]
    }

    fn header_center(&self) -> Vec<Element<'_, Message>> {
        let spacing = cosmic::theme::spacing();
        let shown = if self.shows_title() {
            address::bar_title(&self.page_url, &self.page_title)
        } else {
            self.address.clone()
        };
        let input = text_input(fl!("address-hint"), shown)
            .id(address_id())
            .on_input(Message::AddressChanged)
            .on_submit(|_| Message::Submit)
            .on_focus(Message::AddressFocused)
            .on_unfocus(Message::AddressUnfocused)
            .select_on_focus(true)
            .width(Length::Fill);
        // BR3: what the connection is, while the address shown is the
        // page's (not while the user is typing).
        let input = match (self.editing, self.security()) {
            (false, address::Security::Secure) => input
                .leading_icon(icon::from_name("connection-secure-symbolic").size(16).icon().into()),
            (false, address::Security::NotSecure) => input.leading_icon(
                row::with_capacity(2)
                    .spacing(spacing.space_xxxs)
                    .align_y(Alignment::Center)
                    .push(icon::from_name("security-low-symbolic").size(16).icon())
                    .push(text::caption(fl!("not-secure")))
                    .into(),
            ),
            _ => input,
        };
        // Measured, so a right press on it is told from one on the header.
        vec![container(input).id(address_box_id()).width(Length::Fill).into()]
    }

    fn header_end(&self) -> Vec<Element<'_, Message>> {
        let spacing = cosmic::theme::spacing();
        // BR3: the browser menu; drawn over the page, which is covered while
        // it is open (`sync_covered`).
        let menu = cosmic::widget::popover(
            button::icon(icon::from_name("open-menu-symbolic").size(16))
                .on_press(Message::ToggleAppMenu),
        )
        .on_close(Message::CloseAppMenu)
        .position(cosmic::widget::popover::Position::Bottom);
        if !self.app_menu {
            return vec![menu.into()];
        }
        let mut items = column::with_capacity(2).push(
            // The whole row is the item (`button::text` is only its words).
            cosmic::widget::menu::menu_button(vec![text::body(fl!("clear-and-quit")).into()])
                .on_press(Message::ClearBrowsingData),
        );
        if self.clear_failed {
            items = items.push(
                container(text::caption(fl!("clear-failed")))
                    .padding([spacing.space_xxxs, spacing.space_xs]),
            );
        }
        vec![
            menu.popup(
                container(
                    container(items)
                        .padding(spacing.space_xxs)
                        // The width of Files' menus: the label is long in most
                        // languages.
                        .width(Length::Fixed(360.0))
                        .class(cosmic::theme::Container::Dropdown),
                )
                // Clear of the window's edge, which it is moved up against.
                .padding([0, spacing.space_xxs]),
            )
            .into(),
        ]
    }

    fn view(&self) -> Element<'_, Message> {
        // Inspect follows the state the view shows: iced draws after every
        // update, which may return early from any arm.
        self.publish();
        let spacing = cosmic::theme::spacing();
        // BR2: the page is under the window and seen through this slot, so
        // the slot is transparent (the runtime puts the theme's window colour
        // under the page). A notice (no permission, an engine failure)
        // covers it, opaque.
        match &self.notice {
            Some(notice) => container(text::body(notice.as_str()))
                .center(Length::Fill)
                .padding(spacing.space_l)
                .class(cosmic::theme::Container::custom(|theme| {
                    let bg = theme.cosmic().background(theme.transparent);
                    container::Style {
                        background: Some(Color::from(bg.base).into()),
                        text_color: Some(Color::from(bg.on)),
                        ..Default::default()
                    }
                })),
            None => container(text::caption("")).width(Length::Fill).height(Length::Fill),
        }
        .id(page_area_id())
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    }
}

/// BR9: libcosmic's window corner radius (its `WindowBackground` and
/// header use the same), so the footer's arc is the header's and the window
/// manager's ring.
fn window_corner_radius(theme: &cosmic::cosmic_theme::Theme) -> f32 {
    let r = theme.radius_s()[0];
    if r < 4.0 { r } else { r + 4.0 }
}

/// BR9: the theme's window colour (sRGB, 0-1), under the page until it draws;
/// the opaque one, as the backdrop must be.
fn window_colour(theme: &cosmic::cosmic_theme::Theme) -> [f32; 3] {
    let c = theme.background(false).base;
    [c.red, c.green, c.blue]
}

fn measure_page_area() -> Task<Message> {
    Task::batch([
        cosmic::iced::widget::container::visible_bounds(page_area_id())
            .map(|b| cosmic::Action::App(Message::PageBounds(b))),
        cosmic::iced::widget::container::visible_bounds(address_box_id())
            .map(|b| cosmic::Action::App(Message::AddressBounds(b))),
    ])
}

#[fuchsia::main(logging_tags = ["camellia", "camellia_browser"])]
async fn main() -> Result<()> {
    let config = Config::take_from_startup_handle();
    log::info!("camellia_browser starting; home={}", config.home_url);
    winit_fuchsia_runtime::bootstrap().await?;
    let settings = Settings::default().size(Size::new(1100.0, 720.0));
    cosmic::app::run::<Browser>(settings, config)?;
    winit_fuchsia_runtime::key_sink::set_key_sink(None);
    winit_fuchsia_runtime::shell::remove_child_viewport(engine::PAGE);
    Ok(())
}
