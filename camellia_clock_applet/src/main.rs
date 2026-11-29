// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! `camellia_clock_applet` (ROADMAP F2) — the panel's clock, as its own
//! component.
//!
//! It is an ordinary libcosmic application, exactly as `camellia_panel` is.
//! The only thing that makes it an *applet* is that the panel launches it into
//! its own `applets` collection and embeds its view as a child viewport
//! (A8 §7.1). It has no idea it is inside a panel: it serves
//! `fuchsia.ui.app.ViewProvider`, answers `CreateView2`, and draws.
//!
//! **That is the whole point of the recursion.** The window manager is to a
//! shell surface what the panel is to an applet, and neither relationship
//! needs a protocol of its own — Flatland viewports nest, so a crashing applet
//! takes down its own Flatland session and nothing else.
//!
//! A20a: local time in one of ten formats (right click cycles), a month
//! calendar popup (left click), both choices persisted in `/data`, and one
//! wakeup a minute ([`time_source`]). Design:
//! [documentation/a20a_clock_applet.md](../../documentation/a20a_clock_applet.md).

mod clock;
mod time_source;

use clock::{Prefs, WeekStart};
use cosmic::app::{Core, Settings, Task};
use cosmic::iced::{Alignment, Length, Subscription, window};
use cosmic::widget::{button, column, container, divider, icon, mouse_area, row, text, toggler};
use cosmic::{Application, Element};
use time_source::Sample;

/// The size the applet asks for at start-up, in its own logical pixels. The
/// panel gives it a slot and the real size arrives as a resize, which is what
/// [`ClockApplet::height`] tracks.
const APPLET_WIDTH: f32 = 240.0;
const APPLET_HEIGHT: f32 = 36.0;

/// The calendar popup, in the applet's own logical pixels. Sized
/// arithmetically (E5's rule -- a popup is opened at a size before its content
/// is laid out): padding 2x16, header 48, year progress 20, weekday headers 24
/// plus six rows of 36, month navigation 32, the toggle row 36, and four
/// section gaps of 12, with a little slack. Six rows always, so no month
/// changes the height.
const POPUP_WIDTH: u32 = 360;
const POPUP_HEIGHT: u32 = 488;
const CELL_W: f32 = 40.0;
const CELL_H: f32 = 36.0;
const WEEK_COL_W: f32 = 32.0;

/// U6: the logged-in account's directory for the clock (`state/system/clock`
/// on its volume), bound once at start-up: the applet is relaunched with the
/// shell whenever the account changes.
const USER_STATE: &str = "/user_state";
/// Where the preferences live.
const PREFS_PATH: &str = "/user_state/clock.prefs";

/// U6: bind the account's directory at [`USER_STATE`]. Nothing is bound
/// while nobody is logged in (the defaults, kept for the session only).
fn bind_user_state() {
    if let Err(e) = camellia_session_client::bind_user_state(USER_STATE) {
        log::info!("clock: no account directory ({e:#}); preferences last this session");
    }
}

/// The popup surface's text colour at `alpha` -- the grid's dimming levels.
fn on_colour(alpha: f32) -> cosmic::iced::Color {
    let theme = cosmic::theme::active();
    let on = theme.cosmic().background(theme.transparent).on;
    cosmic::iced::Color { a: alpha, ..cosmic::iced::Color::from(on) }
}

pub struct ClockApplet {
    core: Core,
    /// The latest minute from the time source.
    now: Sample,
    prefs: Prefs,
    /// A8 phase 4d: the calendar popup, while it is open.
    popup: Option<window::Id>,
    /// The month the calendar shows; reset to today's on every open.
    shown: (i64, u32),
    /// The applet's own surface height, in its logical pixels.
    ///
    /// Tracked rather than assumed: the panel sizes the slot, so the height
    /// this applet asked for at start-up is a request, not the answer. It is
    /// the bottom edge the popup hangs from, and getting it wrong moves the
    /// popup by exactly the error.
    height: f32,
}

#[derive(Clone, Debug)]
pub enum Message {
    /// A minute from the time source (or a zone change).
    Sample(Sample),
    /// Left click: open or close the calendar.
    Toggle,
    /// Right click: the next format.
    CycleFormat,
    PrevMonth,
    NextMonth,
    /// The popup's toggle: `true` is Monday first.
    WeekStartsMonday(bool),
    /// The applet's own view koid, which only the raw window handle carries.
    PopupReady(u64),
    /// The popup went away -- dismissed by the window manager, or closed here.
    PopupClosed(window::Id),
    /// The panel gave this applet a different slot.
    Resized(window::Id, f32),
}

fn load_prefs() -> Prefs {
    bind_user_state();
    match std::fs::read_to_string(PREFS_PATH) {
        Ok(text) => Prefs::parse(&text),
        // Absent on first run, or storage not routed: the defaults.
        Err(_) => Prefs::default(),
    }
}

/// Write-then-rename, so a crash mid-write keeps the previous file. A few
/// bytes on a click, so it is done here rather than behind a writer.
fn save_prefs(p: &Prefs) {
    let tmp = format!("{PREFS_PATH}.tmp");
    if let Err(e) =
        std::fs::write(&tmp, p.serialize()).and_then(|_| std::fs::rename(&tmp, PREFS_PATH))
    {
        log::warn!("clock: could not save preferences ({e}); the choice lasts this session");
    }
}

impl ClockApplet {
    fn today(&self) -> clock::Civil {
        clock::civil(self.now.local_secs())
    }

    fn set_prefs(&mut self, prefs: Prefs) {
        if prefs != self.prefs {
            self.prefs = prefs;
            save_prefs(&prefs);
        }
    }

    /// A day of the grid: dimmed outside the shown month, a little dimmed at
    /// the weekend, boxed when it is today.
    fn day_cell(&self, cell: &clock::Cell, today: &clock::Civil) -> Element<'_, Message> {
        let alpha = if !cell.in_month {
            0.3
        } else if cell.weekday >= 5 {
            0.6
        } else {
            1.0
        };
        let label =
            text::body(cell.day.to_string()).class(cosmic::theme::Text::Color(on_colour(alpha)));
        let is_today = cell.in_month
            && (cell.year, cell.month, cell.day) == (today.year, today.month, today.day);
        let boxed = container(label)
            .width(Length::Fixed(CELL_W))
            .height(Length::Fixed(CELL_H))
            .center_x(Length::Fixed(CELL_W))
            .center_y(Length::Fixed(CELL_H));
        if is_today {
            boxed
                .class(cosmic::style::Container::custom(|theme| {
                    let c = theme.cosmic();
                    cosmic::iced::widget::container::Style {
                        border: cosmic::iced::Border {
                            radius: c.corner_radii.radius_xs.into(),
                            width: 1.0,
                            color: cosmic::iced::Color::from(c.background(theme.transparent).on),
                        },
                        ..Default::default()
                    }
                }))
                .into()
        } else {
            boxed.into()
        }
    }

    fn calendar(&self) -> Element<'_, Message> {
        let spacing = cosmic::theme::spacing();
        let today = self.today();
        let dim = |a: f32| cosmic::theme::Text::Color(on_colour(a));

        let header = row![
            icon::from_name("office-calendar-symbolic").size(40),
            text::title2(format!("{} {}", clock::month_name(today.month), today.day)),
        ]
        .spacing(spacing.space_s)
        .align_y(Alignment::Center);

        let progress = clock::year_progress_percent(today.year, today.month, today.day);
        let year_bar = row![
            text::caption(today.year.to_string()).class(dim(0.6)),
            cosmic::widget::determinate_linear(progress as f32 / 100.0)
                .width(Length::Fill)
                .girth(Length::Fixed(6.0)),
            text::caption(format!("{progress}%")).class(dim(0.6)),
        ]
        .spacing(spacing.space_s)
        .align_y(Alignment::Center);

        let (year, month) = self.shown;
        let grid = clock::month_grid(year, month, self.prefs.week_start);
        let caption = |s: String, w: f32| {
            container(text::caption(s).class(dim(0.6)))
                .width(Length::Fixed(w))
                .center_x(Length::Fixed(w))
        };
        let mut heads = row![caption("W".into(), WEEK_COL_W)];
        for wd in self.prefs.week_start.columns() {
            heads = heads.push(caption(clock::weekday_name(wd)[..3].to_uppercase(), CELL_W));
        }
        let mut days = column![heads].spacing(0);
        for (r, cells) in grid.rows.iter().enumerate() {
            let mut line = row![
                container(text::caption(grid.weeks[r].to_string()).class(dim(0.4)))
                    .width(Length::Fixed(WEEK_COL_W))
                    .height(Length::Fixed(CELL_H))
                    .center_x(Length::Fixed(WEEK_COL_W))
                    .center_y(Length::Fixed(CELL_H))
            ];
            for c in cells {
                line = line.push(self.day_cell(c, &today));
            }
            days = days.push(line);
        }

        let nav = row![
            button::icon(icon::from_name("go-previous-symbolic")).on_press(Message::PrevMonth),
            container(
                text::caption(format!("{} {year}", clock::month_name(month).to_uppercase()))
                    .class(dim(0.7))
            )
            .width(Length::Fill)
            .center_x(Length::Fill),
            button::icon(icon::from_name("go-next-symbolic")).on_press(Message::NextMonth),
        ]
        .align_y(Alignment::Center);

        let toggle = row![
            text::body("Week starts on Monday"),
            container(
                toggler(self.prefs.week_start == WeekStart::Monday)
                    .on_toggle(Message::WeekStartsMonday)
            )
            .width(Length::Fill)
            .align_x(Alignment::End),
        ]
        .align_y(Alignment::Center);

        column![
            container(header).width(Length::Fill).center_x(Length::Fill),
            year_bar,
            container(days).width(Length::Fill).center_x(Length::Fill),
            nav,
            divider::horizontal::default(),
            toggle,
        ]
        .spacing(spacing.space_s)
        .into()
    }
}

impl Application for ClockApplet {
    type Executor = cosmic::executor::Default;
    type Flags = ();
    type Message = Message;
    const APP_ID: &'static str = "org.camelliadesktop.ClockApplet";

    fn core(&self) -> &Core {
        &self.core
    }

    fn core_mut(&mut self) -> &mut Core {
        &mut self.core
    }

    fn init(mut core: Core, _flags: ()) -> (Self, Task<Message>) {
        // The same flag block `cosmic::applet::run` sets, and for the same
        // reason a panel needs it (E2 §9): `cosmic::app::run`'s defaults assume
        // a window, and libcosmic's 47-pixel header more than fills a 36-pixel
        // strip. An applet is chrome inside chrome, so it needs this twice
        // over.
        core.window.show_headerbar = false;
        core.window.content_container = false;
        core.window.sharp_corners = true;
        core.window.show_maximize = false;
        core.window.show_minimize = false;
        core.window.show_close = false;
        core.window.use_template = false;
        core.window.border_padding = Some(0);
        time_source::start();
        // UTC until the first sample, which the worker sends at once.
        let now = Sample { utc_secs: time_source::utc_nanos() / 1_000_000_000, offset_secs: 0 };
        let today = clock::civil(now.local_secs());
        (
            ClockApplet {
                core,
                now,
                prefs: load_prefs(),
                popup: None,
                shown: (today.year, today.month),
                height: APPLET_HEIGHT,
            },
            Task::none(),
        )
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Sample(s) => self.now = s,
            Message::CycleFormat => {
                let prefs = Prefs { format: self.prefs.format.next(), ..self.prefs };
                self.set_prefs(prefs);
            }
            Message::PrevMonth | Message::NextMonth => {
                let forward = matches!(message, Message::NextMonth);
                self.shown = clock::step_month(self.shown.0, self.shown.1, forward);
            }
            Message::WeekStartsMonday(monday) => {
                let week_start = if monday { WeekStart::Monday } else { WeekStart::Sunday };
                self.set_prefs(Prefs { week_start, ..self.prefs });
            }
            Message::Toggle => {
                // Pressing it again closes it, as every menu button does.
                if let Some(id) = self.popup.take() {
                    return window::close(id);
                }
                let today = self.today();
                self.shown = (today.year, today.month);
                // A8 phase 4d: an applet asks for a popup exactly as the panel
                // does, on the `WindowSelf` it was already offered -- the koid
                // it names is its **own**, and the window manager resolves it
                // through the panel's `RegisterHostedSurface` declaration.
                // Only the raw window handle carries that koid.
                let Some(id) = self.core.main_window_id() else { return Task::none() };
                return cosmic::iced::runtime::window::run_with_handle(id, |handle| {
                    match handle.as_raw() {
                        cosmic::iced::runtime::window::raw_window_handle::RawWindowHandle::Fuchsia(
                            f,
                        ) => Some(f.view_ref_koid),
                        _ => None,
                    }
                })
                .map(|koid: Option<u64>| match koid {
                    Some(k) => cosmic::Action::App(Message::PopupReady(k)),
                    None => {
                        log::warn!("F1: the clock's window handle is not a Fuchsia one");
                        cosmic::Action::None
                    }
                });
            }
            Message::PopupReady(koid) => {
                if self.popup.is_some() {
                    return Task::none();
                }
                // The anchor is the applet's **whole surface**: it fills its
                // slot in the bar, so its own bounds are the button and there
                // is no widget to measure. Anchored bottom-left, so only the
                // height moves the result.
                let positioner = winit_fuchsia_runtime::popup::Positioner {
                    offset_y: winit_fuchsia_runtime::popup::bar_menu_gap(),
                    ..winit_fuchsia_runtime::popup::Positioner::menu_under(
                        (0, 0, APPLET_WIDTH as u32, self.height as u32),
                        (POPUP_WIDTH, POPUP_HEIGHT),
                    )
                };
                // The two adjacent statements A8 §17.1 describes: the very
                // next `window::open` claims this registration.
                if let Err(e) = winit_fuchsia_runtime::popup::open(koid, positioner) {
                    log::warn!("F1: the clock's CreatePopup failed: {e}");
                    return Task::none();
                }
                let (id, spawn) = window::open(window::Settings {
                    size: cosmic::iced::Size::new(POPUP_WIDTH as f32, POPUP_HEIGHT as f32),
                    exit_on_close_request: false,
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
            Message::Resized(id, height) => {
                if self.core.main_window_id() == Some(id) {
                    self.height = height;
                }
            }
        }
        Task::none()
    }

    /// The popup is a second window, so the applet needs `view_window` --
    /// exactly as the panel does for its system menu.
    fn view_window(&self, id: window::Id) -> Element<'_, Message> {
        if self.popup == Some(id) {
            return container(self.calendar())
                .padding(cosmic::theme::spacing().space_s)
                .width(Length::Fill)
                .height(Length::Fill)
                // The same surface the panel's system menu wears, and for the
                // same three reasons (E2 §11): `background.base` so it reads as
                // a popover rather than a hole, its own `on` for text -- a
                // transparent container inherits nothing -- and **`radius_m`**,
                // which is what the window manager cuts this popup's drop
                // shadow at (`[theme] popup_corner_radius`), so the shadow's
                // inner arc meets the client's corner instead of leaving C6
                // §10's crescent. Transcribed from libcosmic's
                // `applet::popup_container`, since an applet shares no code
                // with the panel.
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
            // A20a: one sample per minute boundary, from the worker -- not a
            // one-second `time::every`, which presented sixty times a minute
            // for a label that changes once.
            time_source::subscription().map(Message::Sample),
            // A8 phase 3: the window manager dismisses a popup (a click
            // elsewhere, or Escape) by injecting an ordinary `CloseRequested`.
            // Observing it is how the applet learns its calendar is gone;
            // without it the clock would refuse to reopen.
            cosmic::iced::event::listen_with(|event, _, id| match event {
                cosmic::iced::Event::Window(cosmic::iced::window::Event::Closed)
                | cosmic::iced::Event::Window(cosmic::iced::window::Event::CloseRequested) => {
                    Some(Message::PopupClosed(id))
                }
                cosmic::iced::Event::Window(cosmic::iced::window::Event::Resized(size)) => {
                    Some(Message::Resized(id, size.height))
                }
                _ => None,
            }),
        ])
    }

    fn view(&self) -> Element<'_, Message> {
        let label = self.prefs.format.render(&self.today());
        // A plain `mouse_area` rather than a button: a bar clock should not
        // grow a hover chip, and it takes both buttons.
        mouse_area(
            container(text::body(label))
                .width(Length::Fill)
                .height(Length::Fill)
                .center_x(Length::Fill)
                .center_y(Length::Fill)
                .align_y(Alignment::Center)
                // Transparent: the panel's own background shows through, so
                // the applet does not have to know the bar's colour.
                .class(cosmic::style::Container::Transparent),
        )
        .on_press(Message::Toggle)
        .on_right_press(Message::CycleFormat)
        .into()
    }
}

#[fuchsia::main(logging_tags = ["camellia", "camellia_clock_applet"])]
async fn main() -> Result<(), anyhow::Error> {
    log::info!("camellia_clock_applet starting");
    // An applet is not a window either: no focus, no window state, no close
    // negotiation (A8 phase 4a's `SurfaceRole`).
    winit_fuchsia_runtime::bootstrap_as(winit_fuchsia_runtime::shell::SurfaceRole::ShellSurface)
        .await?;
    let settings = Settings::default().size(cosmic::iced::Size::new(APPLET_WIDTH, APPLET_HEIGHT));
    cosmic::app::run::<ClockApplet>(settings, ())?;
    Ok(())
}
