// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! A8 phase 2a's fixture: upstream libcosmic's own `examples/multi-window`.
//!
//! The application code below is **upstream's, unmodified** -- a per-window
//! `HashMap`, `iced::window::open` to spawn, `view_window(id)` to draw, and an
//! `event::listen_with` subscription over `window::Event::{Opened,
//! CloseRequested, Closed}`. That is the point of using it: unmodified upstream
//! code running is the evidence that Camellia's multi-window port has no
//! dialect of its own, which a hand-written second window could not give.
//!
//! Only two things are Camellia's: `winit_fuchsia_runtime::bootstrap()` before
//! `run`, exactly as every other Camellia libcosmic app does it, and
//! `show_headerbar` on the main window. Upstream leaves the main window bare
//! and draws a `header_bar()` only on secondary ones, which on Camellia would
//! render a window with **no** visible controls -- correct behaviour (the
//! runtime declares client-side decorations for every window, so the window
//! manager rightly draws nothing) but a confusing thing to look at.
//!
//! Three further Camellia notes, all consequences of Flatland being
//! parent-authoritative rather than of anything here:
//!   * `window::Settings::position` and `decorations` are inert -- placement is
//!     window-manager policy and decorations are a per-koid declaration.
//!   * `CloseRequested` comes from the window manager (A8 phase 2b,
//!     `WatchCloseRequested`), so `exit_on_close_request` and the main
//!     window's confirmation below are both exercised by a real close.
//!   * `size` *is* honoured, via the `camellia:preferred_*` annotations the
//!     runtime attaches to `CreateToplevel`.

use std::collections::HashMap;

use cosmic::app::Core;
use cosmic::iced::core::{Alignment, Length, Point, Rectangle, id};
use cosmic::iced::widget::{column, container, row, scrollable, text};
use cosmic::iced::{self, Subscription, event, window};
use cosmic::prelude::*;
use cosmic::widget::about::About;
use cosmic::widget::{button, divider, header_bar, menu, settings, text as ctext};

/// A8 phase 3: the menu's width, and the height it **opens** at.
///
/// The width is fixed (`auto_width(false)`): 360 is libcosmic's applet menu
/// width (`applet::popup_container`). The height is only a first guess since
/// autosizing landed (E4 §14): the view is wrapped in `autosize`, which
/// measures the content on the first redraw and asks for exactly that height,
/// reaching the window manager as `Popup.Reposition`. A good guess means the
/// fade-in rarely shows the correction, so it is close to the measured
/// content (two lines of text and a button, padded) rather than generous.
const MENU_WIDTH: u32 = 360;
const MENU_HEIGHT: u32 = 140;
/// The most a menu may autosize to before it scrolls instead of growing --
/// libcosmic's applet cap.
const MENU_MAX_HEIGHT: f32 = 1000.0;

/// The `autosize` widget's id for one popup; each popup measures itself.
fn menu_autosize_id(id: window::Id) -> id::Id {
    id::Id::new(format!("menu-autosize-{id:?}"))
}

/// A menu-bar root, wrapped the way `menu::Tree::with_children` wants it.
///
/// `menu::root` returns a `Button`, and `with_children` takes an
/// `RcElementWrapper`; the conversion is not automatic, so it is spelled once
/// here rather than at every root.
fn root_button(label: &'static str) -> cosmic::widget::wrapper::RcElementWrapper<Message> {
    cosmic::widget::wrapper::RcElementWrapper::new(Element::from(menu::root::<
        Message,
        cosmic::Renderer,
    >(label)))
}

/// The identified container wrapping the menu button, so its bounds can be
/// measured. One id per window, because every window has its own button.
fn menu_anchor_id(id: window::Id) -> id::Id {
    id::Id::new(format!("menu-anchor-{id:?}"))
}

#[derive(Debug, Clone, PartialEq)]
pub enum Message {
    CloseWindow(window::Id),
    DragWindow(window::Id),
    /// A8 phase 2b: the window manager asked this window to close.
    ConfirmClose(window::Id),
    KeepOpen,
    WindowOpened(window::Id, Option<Point>),
    WindowClosed(window::Id),
    NewWindow,
    Input(id::Id, String),
    /// A8 phase 3: open a menu anchored to the button that asked for it.
    ShowMenu(window::Id),
    /// The measured bounds of that button, in **window** coordinates, which is
    /// exactly what a `Positioner`'s `anchor_rect` is expressed in.
    MenuAnchor(window::Id, Option<Rectangle>),
    /// Phase 5: open and close the About page, which lives in libcosmic's
    /// context drawer like every COSMIC application's does.
    ToggleAbout,
    OpenUrl(String),
    /// A8 phase 3: the standard libcosmic menu bar's own actions, so the
    /// in-surface path and the popup-surface path are driven from one place.
    ShowMenuFromBar,
    CloseActive,
}

/// A8 phase 3: the action type libcosmic's **standard** menu API is generic
/// over. This is the ordinary path every COSMIC application takes -- what
/// `cosmic-edit` and `cosmic-files` put in their header bars -- and it is here
/// so the two mechanisms can be compared side by side on the same window.
///
/// A `menu::bar` is an **iced overlay**: it draws inside the application's own
/// surface, above its other widgets, and the compositor never learns it
/// exists. There is no view, no koid and no positioner. That is why it needed
/// no Camellia work at all, and why A8's spike (design section 0) concluded
/// that dropdowns, tooltips, context menus and `Application::dialog()` were
/// already done.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MenuAction {
    NewWindow,
    CamelliaPopup,
    About,
    Close,
}

impl menu::Action for MenuAction {
    type Message = Message;

    fn message(&self) -> Self::Message {
        match self {
            MenuAction::NewWindow => Message::NewWindow,
            MenuAction::CamelliaPopup => Message::ShowMenuFromBar,
            MenuAction::About => Message::ToggleAbout,
            MenuAction::Close => Message::CloseActive,
        }
    }
}

pub struct MultiWindow {
    core: Core,
    windows: HashMap<window::Id, Window>,
    /// A8 phase 2b (a Camellia addition): a window with a close to confirm.
    ///
    /// The refusal is the only part of close arbitration that cannot be tested
    /// mechanically -- an application that just closes looks identical to one
    /// that was never asked -- so the fixture has to be able to say no.
    confirming: Option<window::Id>,
    /// A8 phase 3: the popup windows this app has open, so it can tell one
    /// from a toplevel when it closes.
    menus: Vec<window::Id>,
    /// Phase 5: the About page's content. Built once at start-up; libcosmic's
    /// `widget::about` renders it and `context_drawer::about` frames it.
    about: About,
}

pub struct Window {
    input_id: id::Id,
    input_value: String,
}

impl MultiWindow {
    /// A8 phase 3: what a Camellia popup draws. Its own background, border and
    /// corners -- the window manager contributes only the drop shadow around
    /// it, because it owns no pixels inside a popup any more than it does
    /// inside a client-decorated window.
    ///
    /// Wrapped in `autosize` (E4 §14): the popup is exactly as tall as its
    /// content, whatever the font, scale or label length. The autosized axis
    /// must be `Shrink` -- `Fill` would measure as the popup's maximum -- so
    /// the height here is `Shrink` and only the width fills.
    fn view_camellia_popup(&self, id: window::Id) -> Element<'_, Message> {
        let surface = container(
            column![
                text("This is a separate Flatland view."),
                text("The window manager placed it."),
                button::custom(text("Close menu")).on_press(Message::CloseWindow(id)),
            ]
            .spacing(12)
            .align_x(Alignment::Start),
        )
        .padding(16)
        .class(cosmic::style::Container::Dialog(true))
        .width(Length::Fill)
        .height(Length::Shrink);
        cosmic::widget::autosize::autosize(surface, menu_autosize_id(id))
            .auto_width(false)
            .max_height(MENU_MAX_HEIGHT)
            .into()
    }

    /// A8 phase 3: libcosmic's **standard** menu bar, unmodified.
    ///
    /// `menu::bar` / `menu::root` / `menu::items` is the API a COSMIC
    /// application actually uses for a header menu, and `header_start()` is
    /// where it puts it. It renders as an iced overlay inside this surface: no
    /// compositor involvement, no second view, nothing for Camellia to
    /// implement. Open it and the Camellia popup side by side to see the
    /// difference -- this one is clipped by the window, that one is not.
    ///
    /// A **secondary** window gets a shorter bar. Real applications vary their
    /// menus per window (an editor's document window and its preferences
    /// window do not share one), and it makes the two kinds of window
    /// distinguishable at a glance.
    fn menu_bar(&self, primary: bool) -> Element<'_, Message> {
        // Empty: this fixture binds no accelerators. The map is still the
        // argument `menu::items` takes, because a real application's menu
        // labels show their key bindings from it.
        let key_binds = std::collections::HashMap::new();
        let mut file_items = vec![
            menu::Item::Button("New Window", None, MenuAction::NewWindow),
            menu::Item::Button("Show Popup", None, MenuAction::CamelliaPopup),
        ];
        if primary {
            file_items.push(menu::Item::Divider);
            file_items.push(menu::Item::Folder(
                "More".into(),
                vec![menu::Item::Button("Nested item", None, MenuAction::NewWindow)],
            ));
        }
        file_items.push(menu::Item::Divider);
        file_items.push(menu::Item::Button("Close", None, MenuAction::Close));

        let mut roots = vec![menu::Tree::with_children(
            root_button("File"),
            menu::items(&key_binds, file_items),
        )];
        if primary {
            roots.push(menu::Tree::with_children(
                root_button("Help"),
                menu::items(&key_binds, vec![menu::Item::Button("About", None, MenuAction::About)]),
            ));
        }
        // `MenuBar::new` defaults to `ItemHeight::Uniform(30)`, which gives
        // **every** child a 30 px row -- including a divider, which is a
        // `rule::horizontal(1)`, i.e. one pixel of ink in a thirty-pixel slot.
        // That is what made the separators look enormous.
        //
        // `Dynamic` asks each child for its own height instead
        // (`menu_inner.rs:1734-1758`): a `Rule` reports `Length::Fixed(1.0)`
        // and a button reports `Shrink` and is laid out, falling back to the
        // given value only when neither answers. These three builder calls are
        // the standard COSMIC menu configuration -- cosmic-files and
        // cosmic-edit set the same three -- and are effectively part of the
        // API: `menu::bar` alone does not produce a COSMIC-looking menu.
        menu::bar(roots)
            .item_height(menu::ItemHeight::Dynamic(40))
            .item_width(menu::ItemWidth::Uniform(240))
            .spacing(4.0)
            .into()
    }

    /// The body both kinds of window share: a real content area rather than a
    /// 200 px column in the middle of an empty window.
    ///
    /// Laid out with libcosmic's own spacing scale (`theme::spacing()`) and
    /// `settings::section`, which is what gives a COSMIC application its
    /// consistent rhythm -- the numbers are the theme's, not invented here.
    fn view_body(&self, id: window::Id, primary: bool) -> Element<'_, Message> {
        let spacing = cosmic::theme::spacing();
        let Some(w) = self.windows.get(&id) else {
            return container(ctext::body("(no window)")).into();
        };

        let input_id = w.input_id.clone();
        let input = cosmic::widget::text_input::text_input("Type something", &w.input_value)
            .on_input(move |msg| Message::Input(input_id.clone(), msg))
            .id(w.input_id.clone());

        // A8 phase 3: the button is wrapped in an *identified* container so its
        // bounds can be measured. That measurement is the whole point of the
        // fixture -- a `Positioner`'s `anchor_rect` is in the parent surface's
        // own coordinates, so a hard-coded rectangle would prove that a popup
        // appears somewhere, not that it appears under its button.
        let menu_button =
            container(button::suggested("Open popup menu").on_press(Message::ShowMenu(id)))
                .id(menu_anchor_id(id));

        let actions = settings::section().title("Windows and menus").add(
            settings::item::builder("Open another toplevel")
                .description("A second Flatland view, placed by the window manager.")
                .control(button::standard("New Window").on_press(Message::NewWindow)),
        );

        let popup_row = settings::section().title("The two kinds of menu").add(
            settings::item::builder("Window-manager popup")
                .description(
                    "Its own view, anchored to this button and free to leave the window. \
                     The File menu above it is an in-surface overlay and is not.",
                )
                .control(menu_button),
        );

        let heading = column![
            ctext::title2(cosmic::app::ApplicationExt::title(self, id).to_string()),
            ctext::body(if primary {
                "The primary window. Its menu bar carries File and Help."
            } else {
                "A secondary window. Fewer menus, its own title, closes on its own."
            }),
        ]
        .spacing(spacing.space_xxs);

        let typing = settings::section().title("Text entry").add(
            settings::item::builder("Input")
                .description("Proves keyboard focus and the A11 interposer path.")
                .control(input.width(Length::Fixed(220.0))),
        );

        scrollable(
            column![heading, divider::horizontal::default(), actions, popup_row, typing,]
                .spacing(spacing.space_m)
                .padding([spacing.space_m, spacing.space_l])
                // Fill the window. The old layout centred a 200 px column, so
                // every window was mostly empty space whatever its size.
                .width(Length::Fill)
                .max_width(760.0),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    }
}

impl cosmic::Application for MultiWindow {
    type Executor = cosmic::executor::Default;
    type Flags = ();
    type Message = Message;

    #[cfg(not(any(feature = "gpu", feature = "cpu_gpu")))]
    const APP_ID: &'static str = "org.camelliadesktop.CosmicMultiWindow";
    // W4/W5: "Windows (GPU)", the cpu+gpu build (its windows and popups each
    // draw through a swapchain of their own).
    #[cfg(any(feature = "gpu", feature = "cpu_gpu"))]
    const APP_ID: &'static str = "org.camelliadesktop.CosmicMultiWindowGpu";

    fn core(&self) -> &Core {
        &self.core
    }

    fn core_mut(&mut self) -> &mut Core {
        &mut self.core
    }

    fn init(core: Core, _input: Self::Flags) -> (Self, cosmic::app::Task<Self::Message>) {
        let windows = MultiWindow {
            windows: HashMap::from([(
                core.main_window_id().unwrap(),
                Window { input_id: id::Id::new("main"), input_value: String::new() },
            )]),
            core,
            confirming: None,
            menus: Vec::new(),
            about: About::default()
                .name("Camellia Multi-Window")
                .version("0.1.0")
                .author("Camellia Contributors")
                .comments(
                    "A8's fixture: multiple toplevels, close arbitration, and the two kinds of menu Camellia supports -- libcosmic's in-surface menu bar and a window-manager-placed popup surface.",
                )
                .copyright("Copyright 2026 The Camellia Contributors")
                .license("BSD-3-Clause")
                .developers([("Camellia Contributors", "")]),
        };

        (windows, cosmic::app::Task::none())
    }

    /// libcosmic's own confirm-before-exit hook.
    ///
    /// The header bar's close button sends `Action::Cosmic(Action::Close)`,
    /// which `Cosmic::close()` turns into `iced::window::close(main_window)`
    /// **entirely in-process** -- it never reaches the window manager, so
    /// `WatchCloseRequested` cannot fire for it. That is correct: a
    /// client-decorated window's header is the client's own pixels, and the
    /// client's own button is the client's own business. Returning `Some`
    /// overrides the close, which is how libcosmic apps confirm on any
    /// platform.
    fn on_app_exit(&mut self) -> Option<Self::Message> {
        self.core.main_window_id().map(Message::ConfirmClose)
    }

    fn subscription(&self) -> Subscription<Self::Message> {
        event::listen_with(|event, _, id| {
            if let iced::Event::Window(window_event) = event {
                match window_event {
                    // Camellia: upstream closes straight away here. We route
                    // the main window through a confirmation so the window
                    // manager's `CancelClose` path is exercised; secondary
                    // windows still close immediately.
                    window::Event::CloseRequested => Some(Message::ConfirmClose(id)),
                    window::Event::Opened { position, .. } => {
                        Some(Message::WindowOpened(id, position))
                    }
                    window::Event::Closed => Some(Message::WindowClosed(id)),
                    _ => None,
                }
            } else {
                None
            }
        })
    }

    fn update(&mut self, message: Self::Message) -> Task<cosmic::Action<Self::Message>> {
        match message {
            Message::CloseWindow(id) => {
                self.confirming = None;
                window::close(id)
            }
            // C6a: a client cannot move itself, so this reaches the window
            // manager as `WindowSelf.StartMove`, honoured while a press it
            // delivered is still held on **this** window.
            //
            // `Some(id)`, not `None`: `Core::drag(None)` falls back to
            // `main_window` (core.rs:484), so a secondary window asking to be
            // dragged would ask to move the *main* one. The window manager
            // refuses that -- "StartMove for koid ... refused
            // (PressOnAnotherWindow)" -- because C6a validates the request
            // against the press it actually delivered, which is exactly the
            // check that makes StartMove unforgeable.
            Message::DragWindow(id) => self.core().drag(Some(id)),
            Message::ConfirmClose(id) => {
                // A8 phase 3: a dismissed popup arrives here as an ordinary
                // `CloseRequested`, which is the point -- it closes through
                // the app's existing path rather than a second mechanism.
                if self.menus.contains(&id) {
                    return window::close(id);
                }
                if self.core.main_window_id() == Some(id) {
                    self.confirming = Some(id);
                    // Decline for now. The window manager keeps the window
                    // exactly as it is and starts its deadline; answering
                    // nothing at all would let the deadline close us, which is
                    // the other half worth watching.
                    cosmic::task::future(async { cosmic::Action::None })
                } else {
                    window::close(id)
                }
            }
            Message::KeepOpen => {
                self.confirming = None;
                Task::none()
            }
            Message::WindowClosed(id) => {
                // A8 phase 3: a popup closing is not an application window
                // closing. Without this, dismissing a menu could empty
                // `windows` and exit the app.
                if let Some(i) = self.menus.iter().position(|m| *m == id) {
                    self.menus.remove(i);
                    return Task::none();
                }
                self.windows.remove(&id);
                // With `exit_on_close(false)` nothing exits for us any more:
                // that one flag also clears `Core::exit_on_main_window_closed`
                // (app/mod.rs:62-72), so an application that wants to be
                // consulted about closing has to own the exit rule as well.
                //
                // Upstream's rule is the one restored here -- the main window
                // *is* the application, so closing it takes its secondaries
                // with it -- plus the case upstream cannot reach, where the
                // main window outlives nothing and the last secondary closes.
                if self.core.main_window_id() == Some(id) || self.windows.is_empty() {
                    return cosmic::iced::exit();
                }
                Task::none()
            }
            Message::WindowOpened(id, ..) => {
                if let Some(window) = self.windows.get(&id) {
                    cosmic::widget::text_input::focus(window.input_id.clone())
                } else {
                    Task::none()
                }
            }
            Message::ShowMenu(id) => {
                // Measure first: the anchor rectangle has to be real.
                cosmic::iced::widget::container::visible_bounds(menu_anchor_id(id))
                    .map(move |b| cosmic::Action::App(Message::MenuAnchor(id, b)))
            }
            Message::MenuAnchor(id, bounds) => {
                let Some(b) = bounds else {
                    log::warn!("A8: the menu button has no visible bounds; not opening");
                    return Task::none();
                };
                // The libcosmic-shaped API (E4 §15): a `window::Id` of our
                // own, a positioner in this window's logical coordinates, and
                // `get_popup`, which resolves the parent's koid through the
                // window handle and keeps `CreatePopup` and the claiming
                // `window::open` adjacent inside one task. `MENU_HEIGHT` is the
                // opening size; `autosize` in `view_camellia_popup` corrects it.
                let positioner = winit_fuchsia_runtime::popup::Positioner::menu_under(
                    (b.x as u32, b.y as u32, b.width as u32, b.height as u32),
                    (MENU_WIDTH, MENU_HEIGHT),
                );
                let popup_id = window::Id::unique();
                self.menus.push(popup_id);
                winit_fuchsia_runtime::popup::get_popup(
                    winit_fuchsia_runtime::popup::PopupSettings::new(id, popup_id, positioner),
                )
            }
            Message::ToggleAbout => {
                let showing = self.core.window.show_context;
                self.set_show_context(!showing);
                Task::none()
            }
            Message::OpenUrl(url) => {
                // No browser on this platform; the log line is the whole of it.
                log::info!("A8 phase 5: About link {url}");
                Task::none()
            }
            Message::ShowMenuFromBar => {
                // Routed through the same arm the button uses, so the two
                // entry points cannot drift -- C6c's rule.
                let Some(id) = self.core.focused_window().or_else(|| self.core.main_window_id())
                else {
                    return Task::none();
                };
                self.update(Message::ShowMenu(id))
            }
            Message::CloseActive => {
                let Some(id) = self.core.focused_window().or_else(|| self.core.main_window_id())
                else {
                    return Task::none();
                };
                self.update(Message::ConfirmClose(id))
            }
            Message::NewWindow => {
                let count = self.windows.len() + 1;

                let (id, spawn_window) = window::open(window::Settings {
                    position: Default::default(),
                    exit_on_close_request: count % 2 == 0,
                    decorations: false,
                    ..Default::default()
                });

                self.windows.insert(
                    id,
                    Window {
                        input_id: id::Id::new(format!("window_{count}")),
                        input_value: String::new(),
                    },
                );
                _ = self.set_window_title(format!("window_{count}"), id);

                spawn_window.map(|id| cosmic::Action::App(Message::WindowOpened(id, None)))
            }
            Message::Input(id, value) => {
                if let Some((_, w)) = self.windows.iter_mut().find(|e| e.1.input_id == id) {
                    w.input_value = value;
                }

                Task::none()
            }
        }
    }

    fn view_window(&self, id: window::Id) -> Element<'_, Self::Message> {
        // A8 phase 3, and it must be **first**. A popup is not in `windows`,
        // so the early return below claimed it and drew "(no window)" -- an
        // unstyled, transparent container, which on device read as an empty
        // outline with a drop shadow.
        if self.menus.contains(&id) {
            return self.view_camellia_popup(id);
        }

        let primary = self.core.main_window_id() == Some(id);
        let focused = self.core().focused_window().map(|i| i == id).unwrap_or_default();
        let spacing = cosmic::theme::spacing();

        if primary {
            // A8 phase 2b: a visible refusal. Without something on screen, an
            // application that declined a close and one that was never asked
            // look identical.
            if self.confirming == Some(id) {
                return container(
                    column![
                        ctext::title3("Close this window?"),
                        ctext::body("Closing the primary window closes the application."),
                        row![
                            button::standard("Keep it open").on_press(Message::KeepOpen),
                            button::destructive("Close").on_press(Message::CloseWindow(id)),
                        ]
                        .spacing(spacing.space_s),
                    ]
                    .spacing(spacing.space_m)
                    .align_x(Alignment::Center),
                )
                .center_x(Length::Fill)
                .center_y(Length::Fill)
                .into();
            }
            // The primary window's header is libcosmic's own (`view_main`), so
            // its menu bar goes in `header_start()` rather than being drawn
            // here -- which is where a real COSMIC application puts it.
            //
            // C23: no `Container::Background` here. `view_main` already paints
            // the window background, rounded at the window radius
            // (`radius_s + 4`); `Background` rounds at `radius_s`, so a
            // full-window one has tighter corners than the window, and on
            // Flatland -- which cannot clip a client to the WM's arc, as
            // Wayland's compositor does -- they showed past the ring at the
            // bottom (the top is under the header).
            return container(self.view_body(id, true))
                .width(Length::Fill)
                .height(Length::Fill)
                .into();
        }

        // A secondary window draws its own header bar, because `view_main`'s
        // only runs for the primary one.
        container(column![
            header_bar()
                // A8 phase 3: a COSMIC application's menu lives in the header.
                // For the primary window that is `header_start()`; here, where
                // the header is ours, it is `.start(..)` -- the same widget in
                // the same place, reached two ways.
                .start(self.menu_bar(false))
                .title(cosmic::app::ApplicationExt::title(self, id))
                // Camellia deviation from upstream, and the second of two.
                // `header_bar()` is draggable only if given `.on_drag(..)`
                // (`widget/header_bar.rs:431`); libcosmic's own `view_main`
                // template sets it (`app/mod.rs:782`) and this example does
                // not, so upstream's secondary windows cannot be moved by
                // their header on any platform. Camellia routes the drag to
                // `WindowSelf.StartMove` (C6a), which is what we want to
                // exercise here, so wire it.
                .on_drag(Message::DragWindow(id))
                .on_close(Message::CloseWindow(id))
                .focused(focused),
            // C23: transparent, like the primary's: the `WindowBackground`
            // below rounds at the window radius, and a `Background` here
            // (`radius_s`) would poke past the WM's arc at the bottom.
            container(self.view_body(id, false)).width(Length::Fill).height(Length::Fill),
        ])
        .class(cosmic::theme::Container::WindowBackground)
        .into()
    }

    /// Phase 5: the menu bar in the primary window's real header.
    fn header_start(&self) -> Vec<Element<'_, Self::Message>> {
        vec![self.menu_bar(true)]
    }

    /// Phase 5: About, in libcosmic's context drawer -- the same place every
    /// COSMIC application puts it, rendered by `widget::about` from the
    /// `About` struct built at start-up. Enabling the `about` feature is the
    /// whole of what it cost.
    fn context_drawer(&self) -> Option<cosmic::app::context_drawer::ContextDrawer<'_, Message>> {
        if !self.core.window.show_context {
            return None;
        }
        Some(
            cosmic::app::context_drawer::about(
                &self.about,
                |url| Message::OpenUrl(url.to_string()),
                Message::ToggleAbout,
            )
            .title("About"),
        )
    }

    fn view(&self) -> Element<'_, Self::Message> {
        self.view_window(self.core.main_window_id().unwrap())
    }
}

#[fuchsia::main(logging_tags = ["camellia", "cosmic_multi_window_app"])]
async fn main() -> Result<(), anyhow::Error> {
    log::info!("cosmic_multi_window_app starting");
    winit_fuchsia_runtime::bootstrap().await?;

    let settings = cosmic::app::Settings::default()
        .size(cosmic::iced::Size::new(720.0, 560.0))
        // A8 phase 2b, and the thing that makes any of it observable.
        //
        // `exit_on_close` defaults **true**, and `app/mod.rs:62-72` writes that
        // one flag into both `window_settings.exit_on_close_request` (so iced
        // closes a window itself the moment it sees `CloseRequested`, never
        // telling the application) and `Core::exit_on_main_window_closed`. An
        // application that wants to confirm has to opt out of both, which is
        // exactly what a real editor would do -- and it then owes the exit
        // itself, which `WindowClosed` does below.
        .exit_on_close(false)
        // Upstream draws no header on the main window; on Camellia that would
        // leave it with no visible controls at all, since the runtime declares
        // client-side decorations for every window and the window manager
        // therefore draws none. See the module comment.
        .client_decorations(true);
    cosmic::app::run::<MultiWindow>(settings, ())?;
    Ok(())
}
