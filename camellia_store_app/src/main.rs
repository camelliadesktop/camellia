// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! P5: the Store. Browse the catalogue, install, open, update and uninstall
//! (asking whether to keep the app's files), and start the system update.
//! Launched by the window manager into its privileged collection, the only
//! place `camellia.apps.Installer` and `Catalog` are offered
//! (documentation/p5_store_app.md).

mod client;
mod model;

use std::collections::HashMap;

use camellia_apps::catalog::CatalogApp;
use cosmic::app::{Core, Settings, Task};
use cosmic::iced::{Alignment, Length};
use cosmic::widget::{self, button, column, container, icon, nav_bar, row, scrollable, text};
use cosmic::{Application, Element};

use client::Snapshot;
use model::{AppRow, Primary, Removal};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    Explore,
    Installed,
    Updates,
}

impl Page {
    const ALL: [Page; 3] = [Page::Explore, Page::Installed, Page::Updates];

    fn title(self) -> &'static str {
        match self {
            Page::Explore => "Explore",
            Page::Installed => "Installed",
            Page::Updates => "Updates",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Page::Explore => "system-software-install-symbolic",
            Page::Installed => "package-x-generic-symbolic",
            Page::Updates => "view-refresh-symbolic",
        }
    }
}

#[derive(Clone, Debug)]
#[allow(clippy::large_enum_variant)] // One snapshot per load; not a hot path.
enum Message {
    Reload,
    Loaded(Result<(Snapshot, Option<String>), String>),
    Icon(String, Result<Vec<u8>, String>),
    Select(String),
    Back,
    Listing(String, Result<CatalogApp, String>),
    /// P7: the listing read before an install from a row, to show what the
    /// app asks for.
    ConsentListing(String, Result<CatalogApp, String>),
    ConfirmInstall(String),
    CancelInstall,
    Primary(String),
    AskUninstall(String),
    Uninstall(String, bool),
    CancelUninstall,
    RemoveUpdate(String),
    Done(String, Result<(), String>),
    Opened(Result<(), String>),
    UpdateAll,
    SystemUpdate,
    SystemStarted(Result<(), String>),
}

enum ListingState {
    Loading,
    Loaded(Box<CatalogApp>),
    Failed(String),
}

struct App {
    core: Core,
    nav: nav_bar::Model,
    rows: Vec<AppRow>,
    system_update: String,
    icons: HashMap<String, icon::Handle>,
    /// The app page on show, and its listing state.
    selected: Option<String>,
    listing: ListingState,
    /// The package a call is running for (one at a time).
    busy: Option<String>,
    /// Packages still to update after the current one ("Update all").
    queue: Vec<String>,
    /// Asking "Uninstall ...?" for this package.
    confirm: Option<String>,
    /// P7: asking "Install ...?" for this package, with what it may do.
    consent: Option<(String, Vec<String>)>,
    /// A sentence for the user, about the last thing that happened.
    status: Option<String>,
    loaded: bool,
}

impl App {
    fn page(&self) -> Page {
        self.nav.active_data::<Page>().copied().unwrap_or(Page::Explore)
    }

    fn row(&self, package: &str) -> Option<&AppRow> {
        self.rows.iter().find(|r| r.package == package)
    }

    fn name(&self, package: &str) -> String {
        self.row(package).map(|r| r.name.clone()).unwrap_or_else(|| package.to_string())
    }

    fn reload(&self, refresh: bool) -> Task<Message> {
        client::load(refresh, Message::Loaded)
    }

    fn start_install(&mut self, package: String) -> Task<Message> {
        let name = self.name(&package);
        self.busy = Some(package.clone());
        client::install(package.clone(), name, move |res| Message::Done(package.clone(), res))
    }

    /// Starts the next queued update, if any and nothing runs.
    fn next_in_queue(&mut self) -> Task<Message> {
        if self.busy.is_some() {
            return Task::none();
        }
        let Some(package) = self.queue.pop() else { return Task::none() };
        let name = self.name(&package);
        self.busy = Some(package.clone());
        client::install(package.clone(), name, move |r| Message::Done(package.clone(), r))
    }

    fn app_icon(&self, package: &str, size: u16) -> Element<'_, Message> {
        match self.icons.get(package) {
            Some(handle) => widget::icon(handle.clone()).size(size).into(),
            None => icon::from_name("application-x-executable").size(size).into(),
        }
    }

    fn action(&self, r: &AppRow) -> Element<'_, Message> {
        if self.busy.as_deref() == Some(r.package.as_str()) {
            return text::body("Working…").into();
        }
        let enabled = self.busy.is_none();
        let b = match r.primary() {
            Primary::Install => button::suggested("Install"),
            Primary::Update => button::suggested("Update"),
            Primary::Open => button::standard("Open"),
        };
        if enabled { b.on_press(Message::Primary(r.package.clone())).into() } else { b.into() }
    }

    fn row_view<'a>(&'a self, r: &'a AppRow) -> Element<'a, Message> {
        let info = column::with_capacity(2)
            .push(text::heading(r.name.clone()))
            .push(text::caption(r.summary.clone()))
            .width(Length::Fill);
        let body = row::with_capacity(3)
            .push(self.app_icon(&r.package, 48))
            .push(info)
            .push(self.action(r))
            .spacing(cosmic::theme::spacing().space_s)
            .align_y(Alignment::Center);
        let card = button::custom(body)
            .on_press(Message::Select(r.package.clone()))
            .class(cosmic::theme::Button::Text)
            .width(Length::Fill)
            .padding(cosmic::theme::spacing().space_xs);
        container(card).class(cosmic::style::Container::Card).width(Length::Fill).into()
    }

    fn list_view(&self) -> Element<'_, Message> {
        let spacing = cosmic::theme::spacing();
        let page = self.page();
        let rows: Vec<&AppRow> = match page {
            Page::Explore => self.rows.iter().collect(),
            Page::Installed => model::installed(&self.rows),
            Page::Updates => model::updates(&self.rows),
        };
        let mut col = column::with_capacity(rows.len() + 3)
            .spacing(spacing.space_xs)
            .push(text::title2(page.title()));
        if page == Page::Updates {
            let mut actions = row::with_capacity(2).spacing(spacing.space_s);
            if !rows.is_empty() && self.busy.is_none() {
                actions =
                    actions.push(button::suggested("Update all").on_press(Message::UpdateAll));
            }
            if !self.system_update.is_empty() {
                let b = button::standard("Update the system");
                actions = actions.push(if self.busy.is_none() {
                    b.on_press(Message::SystemUpdate)
                } else {
                    b
                });
            }
            col = col.push(actions);
        }
        if rows.is_empty() {
            col = col.push(text::body(match (page, self.loaded) {
                (_, false) => "Loading the Store…",
                (Page::Updates, true) => "Everything is up to date.",
                (Page::Installed, true) => "No apps installed from the Store yet.",
                (Page::Explore, true) => "Nothing to show yet.",
            }));
        }
        for r in rows {
            col = col.push(self.row_view(r));
        }
        col.into()
    }

    fn app_view(&self, package: &str) -> Element<'_, Message> {
        let spacing = cosmic::theme::spacing();
        let Some(r) = self.row(package) else {
            return text::body("This app is no longer offered.").into();
        };
        let mut head = column::with_capacity(4)
            .push(text::title2(r.name.clone()))
            .push(text::body(r.summary.clone()))
            .width(Length::Fill);
        if let ListingState::Loaded(l) = &self.listing {
            head = head.push(text::caption(l.metadata.developer.name.clone()));
        }
        let version = match &r.installed_version {
            Some(v) if v != &r.version => format!("Version {} (installed {v})", r.version),
            _ => format!("Version {}", r.version),
        };
        head = head.push(text::caption(version));
        let mut actions = row::with_capacity(2).spacing(spacing.space_s).push(self.action(r));
        if self.busy.is_none() {
            match r.removal() {
                Some(Removal::Uninstall) => {
                    actions = actions.push(
                        button::destructive("Uninstall")
                            .on_press(Message::AskUninstall(r.package.clone())),
                    );
                }
                Some(Removal::RemoveUpdate) => {
                    actions = actions.push(
                        button::standard("Remove update")
                            .on_press(Message::RemoveUpdate(r.package.clone())),
                    );
                }
                None => {}
            }
        }
        let top = row::with_capacity(3)
            .push(self.app_icon(package, 96))
            .push(head)
            .push(actions)
            .spacing(spacing.space_m)
            .align_y(Alignment::Center);
        let mut col = column::with_capacity(12)
            .spacing(spacing.space_m)
            .push(
                button::icon(icon::from_name("go-previous-symbolic").size(16))
                    .on_press(Message::Back),
            )
            .push(top);
        if r.in_image && r.removal().is_none() {
            col = col.push(text::caption("Included with Camellia."));
        }
        let l = match &self.listing {
            ListingState::Loaded(l) => l,
            ListingState::Loading => return col.push(text::body("Loading…")).into(),
            ListingState::Failed(err) => {
                return col.push(text::body(format!("Could not load app details: {err}"))).into();
            }
        };
        let m = &l.metadata;
        let section = |title: &'static str, body: Vec<String>| -> Element<'_, Message> {
            let mut c = column::with_capacity(body.len() + 1)
                .spacing(spacing.space_xxs)
                .push(text::heading(title));
            for p in body {
                c = c.push(text::body(p));
            }
            c.into()
        };
        // P7: what it may do, above everything else: Install is consent.
        let can = model::permission_lines(&m.permissions);
        if !can.is_empty() {
            col = col.push(section("This app can", can));
        }
        if !m.description.is_empty() {
            col = col.push(section("About", model::paragraphs(&m.description)));
        }
        if !m.release_notes.is_empty() {
            col = col.push(section("What's new", model::paragraphs(&m.release_notes)));
        }
        let rating = if m.content_rating.ratings.is_empty() {
            "Suitable for everyone".to_string()
        } else {
            m.content_rating
                .ratings
                .iter()
                .map(|(k, v)| format!("{k}: {v}"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let privacy = match (m.privacy.collects.is_empty(), m.privacy.network) {
            (true, false) => "Collects no data and does not use the network.".to_string(),
            (true, true) => "Collects no data; uses the network.".to_string(),
            (false, _) => format!("Collects: {}.", m.privacy.collects.join(", ")),
        };
        col = col.push(section(
            "Information",
            vec![
                format!("Licence: {}", m.license),
                format!("Category: {}", m.categories.join(", ")),
                format!("Age rating: {rating}"),
                format!("Privacy: {privacy}"),
                format!("Languages: {}", m.languages.join(", ")),
            ],
        ));
        let links: Vec<String> = [
            ("Website", &m.links.homepage),
            ("Support", &m.links.support),
            ("Source", &m.links.source),
            ("Privacy policy", &m.links.privacy_policy),
        ]
        .iter()
        .filter(|(_, v)| !v.is_empty())
        .map(|(k, v)| format!("{k}: {v}"))
        .collect();
        if !links.is_empty() {
            col = col.push(section("Links", links));
        }
        col.into()
    }
}

impl Application for App {
    type Executor = cosmic::executor::Default;
    type Flags = ();
    type Message = Message;
    const APP_ID: &'static str = "org.camelliadesktop.Store";

    fn core(&self) -> &Core {
        &self.core
    }

    fn core_mut(&mut self) -> &mut Core {
        &mut self.core
    }

    fn init(mut core: Core, _flags: ()) -> (Self, Task<Message>) {
        core.set_header_title("Application Store".to_string());
        let mut nav = nav_bar::Model::default();
        for page in Page::ALL {
            let entity = nav
                .insert()
                .text(page.title())
                .icon(icon::from_name(page.icon()).size(16))
                .data(page);
            if page == Page::Explore {
                entity.activate();
            }
        }
        let app = App {
            core,
            nav,
            rows: Vec::new(),
            system_update: String::new(),
            icons: HashMap::new(),
            selected: None,
            listing: ListingState::Loading,
            busy: None,
            queue: Vec::new(),
            confirm: None,
            consent: None,
            status: None,
            loaded: false,
        };
        let task = app.reload(true);
        (app, task)
    }

    fn nav_model(&self) -> Option<&nav_bar::Model> {
        Some(&self.nav)
    }

    fn on_nav_select(&mut self, id: nav_bar::Id) -> Task<Message> {
        self.nav.activate(id);
        self.selected = None;
        self.listing = ListingState::Loading;
        // Opening Updates checks the catalogue again, as the Store does when
        // it opens (P6 adds the timer).
        if self.page() == Page::Updates && self.busy.is_none() {
            self.reload(true)
        } else {
            Task::none()
        }
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Reload => {
                let mut tasks = vec![self.reload(true)];
                if let Some(package) = self.selected.clone() {
                    if !matches!(self.listing, ListingState::Loaded(_)) {
                        self.listing = ListingState::Loading;
                        tasks.push(client::listing(package.clone(), move |r| {
                            Message::Listing(package.clone(), r)
                        }));
                    }
                }
                return Task::batch(tasks);
            }
            Message::Loaded(Ok((snapshot, warning))) => {
                self.loaded = true;
                self.rows = model::rows(&snapshot.entries, &snapshot.installed);
                self.system_update = snapshot.system_update;
                if warning.is_some() {
                    self.status = warning;
                }
                return Task::batch(
                    self.rows
                        .iter()
                        .filter(|r| !self.icons.contains_key(&r.package))
                        .map(|r| r.package.clone())
                        .map(|p| client::icon(p.clone(), move |r| Message::Icon(p.clone(), r))),
                );
            }
            Message::Loaded(Err(e)) => {
                self.loaded = true;
                self.status = Some(e);
            }
            Message::Icon(package, Ok(bytes)) => {
                self.icons.insert(package, icon::from_svg_bytes(bytes));
            }
            Message::Icon(package, Err(e)) => log::info!("P5: no icon for {package}: {e}"),
            Message::Select(package) => {
                self.selected = Some(package.clone());
                self.listing = ListingState::Loading;
                return client::listing(package.clone(), move |r| {
                    Message::Listing(package.clone(), r)
                });
            }
            Message::Back => {
                self.selected = None;
                self.listing = ListingState::Loading;
            }
            Message::Listing(package, Ok(listing))
                if self.selected.as_deref() == Some(package.as_str()) =>
            {
                self.listing = ListingState::Loaded(Box::new(listing));
            }
            Message::Listing(_, Ok(_)) => {}
            Message::Listing(package, Err(e)) => {
                if self.selected.as_deref() == Some(package.as_str()) {
                    self.listing = ListingState::Failed(e.clone());
                }
                self.status = Some(e);
            }
            Message::Primary(package) => {
                let Some(r) = self.row(&package).cloned() else { return Task::none() };
                self.status = None;
                match r.primary() {
                    Primary::Open => return client::open(r.app_id, Message::Opened),
                    // P7: an install is consent, so the user sees what the app
                    // asks for first: on its page they are listed; from a row
                    // the listing is read and, if it asks for anything, a
                    // dialog shows it.
                    Primary::Install
                        if !(self.selected.as_deref() == Some(package.as_str())
                            && matches!(self.listing, ListingState::Loaded(_))) =>
                    {
                        if self.busy.is_some() {
                            return Task::none();
                        }
                        self.busy = Some(package.clone());
                        return client::listing(package.clone(), move |r| {
                            Message::ConsentListing(package.clone(), r)
                        });
                    }
                    Primary::Install | Primary::Update => {
                        if self.busy.is_some() {
                            return Task::none();
                        }
                        return self.start_install(package);
                    }
                }
            }
            Message::ConsentListing(package, Ok(listing)) => {
                if self.busy.as_deref() != Some(package.as_str()) {
                    return Task::none();
                }
                let lines = model::permission_lines(&listing.metadata.permissions);
                if lines.is_empty() {
                    return self.start_install(package);
                }
                self.busy = None;
                self.consent = Some((package, lines));
            }
            Message::ConsentListing(package, Err(e)) => {
                if self.busy.as_deref() == Some(package.as_str()) {
                    self.busy = None;
                }
                self.status = Some(e);
            }
            Message::ConfirmInstall(package) => {
                self.consent = None;
                if self.busy.is_some() {
                    return Task::none();
                }
                return self.start_install(package);
            }
            Message::CancelInstall => self.consent = None,
            Message::AskUninstall(package) => self.confirm = Some(package),
            Message::CancelUninstall => self.confirm = None,
            Message::Uninstall(package, keep) => {
                self.confirm = None;
                if self.busy.is_some() {
                    return Task::none();
                }
                self.status = None;
                let name = self.name(&package);
                self.busy = Some(package.clone());
                return client::uninstall(package.clone(), name, keep, move |r| {
                    Message::Done(package.clone(), r)
                });
            }
            Message::RemoveUpdate(package) => {
                if self.busy.is_some() {
                    return Task::none();
                }
                self.status = None;
                let name = self.name(&package);
                self.busy = Some(package.clone());
                return client::uninstall(package.clone(), name, true, move |r| {
                    Message::Done(package.clone(), r)
                });
            }
            Message::Done(package, result) => {
                if self.busy.as_deref() == Some(package.as_str()) {
                    self.busy = None;
                }
                match result {
                    Ok(()) => log::info!("P5: {package}: done"),
                    Err(e) => {
                        self.queue.clear();
                        self.status = Some(e);
                    }
                }
                return Task::batch([self.reload(false), self.next_in_queue()]);
            }
            Message::Opened(Err(e)) => self.status = Some(e),
            Message::Opened(Ok(())) => {}
            Message::UpdateAll => {
                if self.busy.is_some() {
                    return Task::none();
                }
                self.queue = model::updates(&self.rows).iter().map(|r| r.package.clone()).collect();
                return self.next_in_queue();
            }
            Message::SystemUpdate => return client::system_update(Message::SystemStarted),
            Message::SystemStarted(Ok(())) => {
                self.status = Some(
                    "Downloading the system update. You'll be asked to restart when it's ready."
                        .into(),
                );
            }
            Message::SystemStarted(Err(e)) => self.status = Some(e),
        }
        Task::none()
    }

    fn dialog(&self) -> Option<Element<'_, Message>> {
        if let Some((package, lines)) = &self.consent {
            let name = self.name(package);
            let mut body = column::with_capacity(lines.len() + 1)
                .spacing(cosmic::theme::spacing().space_xxs)
                .push(text::body(format!("{name} will be able to:")));
            for line in lines {
                body = body.push(text::body(format!("•  {line}")));
            }
            body = body.push(text::caption("You can change this later in Settings > Apps."));
            return Some(
                widget::dialog()
                    .title(format!("Install {name}?"))
                    .control(body)
                    .primary_action(
                        button::suggested("Install")
                            .on_press(Message::ConfirmInstall(package.clone())),
                    )
                    .secondary_action(button::standard("Cancel").on_press(Message::CancelInstall))
                    .into(),
            );
        }
        let package = self.confirm.clone()?;
        let name = self.name(&package);
        Some(
            widget::dialog()
                .title(format!("Uninstall {name}?"))
                .body(format!(
                    "Keep {name}'s files in Application Data > Uninstalled, or delete them. Its settings \
                     are removed either way."
                ))
                .primary_action(button::standard("Keep its files").on_press(Message::Uninstall(package.clone(), true)))
                .secondary_action(button::destructive("Delete its files").on_press(Message::Uninstall(package, false)))
                .tertiary_action(button::text("Cancel").on_press(Message::CancelUninstall))
                .into(),
        )
    }

    fn view(&self) -> Element<'_, Message> {
        let spacing = cosmic::theme::spacing();
        let body = match self.selected.as_deref() {
            Some(package) => self.app_view(package),
            None => self.list_view(),
        };
        let mut col = column::with_capacity(3).spacing(spacing.space_s);
        if let Some(status) = &self.status {
            let bar = row::with_capacity(2)
                .push(text::body(status.clone()).width(Length::Fill))
                .push(button::standard("Try again").on_press(Message::Reload))
                .spacing(spacing.space_s)
                .align_y(Alignment::Center);
            col = col.push(
                container(bar).padding(spacing.space_xs).class(cosmic::style::Container::Card),
            );
        }
        col = col.push(body);
        scrollable(container(col).padding([spacing.space_s, spacing.space_l]).width(Length::Fill))
            .into()
    }
}

#[fuchsia::main(logging_tags = ["camellia", "camellia_store_app"])]
async fn main() -> Result<(), anyhow::Error> {
    log::info!("camellia_store_app starting");
    winit_fuchsia_runtime::bootstrap().await?;
    let settings = Settings::default().size(cosmic::iced::Size::new(900.0, 720.0));
    cosmic::app::run::<App>(settings, ())?;
    Ok(())
}
