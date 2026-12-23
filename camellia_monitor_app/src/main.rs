// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! M1: the System Monitor (documentation/m1_system_monitor.md). Three pages
//! -- Apps, Processes, Resources -- over the sources `sampler.rs` reads on
//! the runtime's worker, and Quit and Force Quit through
//! `camellia.apps.AppControl` (the app host).

use camellia_l10n::fl;

camellia_l10n::catalogue!();

mod graph;
mod pages;
#[cfg(test)]
mod routing;
mod rows;
mod sampler;

use camellia_monitor::cpu::CpuUsage;
use camellia_monitor::disk::DiskBreakdown;
use camellia_monitor::memory::MemoryBreakdown;
use camellia_monitor::ring::Ring;
use cosmic::app::{Core, Settings, Task};
use cosmic::iced::{Size, Subscription};
use cosmic::widget::{button, nav_bar};
use cosmic::{Application, Element};
use fidl_camellia_apps as fapps;
use rows::{Components, SortBy};
use sampler::{NetRow, Page, Pressure, Source, Update};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// 60 s of history: the CPU and memory graphs sample each second, disk
/// and network every two.
const HISTORY_1S: usize = 60;
const HISTORY_2S: usize = 30;

#[derive(Clone, Debug)]
pub enum Message {
    Update(Update),
    Library(camellia_apps::Library),
    SelectApp(String),
    Quit,
    /// The Processes page's "Quit app": the Apps page's Quit, for this app.
    QuitApp(String),
    AskForceQuit,
    ForceQuit(String),
    CloseDialog,
    Quitted {
        app_id: String,
        result: Result<bool, String>,
    },
    ForceQuitted {
        app_id: String,
        result: Result<(), String>,
    },
    Query(String),
    Sort(SortBy),
    /// A Processes row opened or closed, by principal id.
    Toggle(u64),
}

/// A question or an answer over the page (§5.2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Dialog {
    /// "Force Quit X? Unsaved work is lost."
    ConfirmForceQuit(String),
    /// Quit was declined: the app may have unsaved work.
    Declined(String),
    Failed {
        app_id: String,
        forced: bool,
        why: String,
    },
}

/// Everything the Resources page draws.
pub struct Resources {
    pub cpu: Option<CpuUsage>,
    pub cpu_history: Ring,
    pub memory: Option<MemoryBreakdown>,
    pub memory_history: Ring,
    pub pressure: Option<Pressure>,
    pub disk: Option<DiskBreakdown>,
    pub disk_reads: Option<f64>,
    pub disk_writes: Option<f64>,
    pub disk_history: Ring,
    pub network: Vec<NetRow>,
    pub network_history: Ring,
}

/// What the page shows and what the last action did, for scripted tests
/// to wait on (`root/ui`): the T3 scenarios `monitor_force_quit`,
/// (DEBT19) `files_idle_cpu` and (DEBT21) `apps_idle_cpu`.
struct UiInspect {
    apps_listed: fuchsia_inspect::UintProperty,
    last_action: fuchsia_inspect::StringProperty,
    /// DEBT19: `apps/<app id>/cpu_permille`, each listed app's share of the
    /// machine over the sampler's last interval (published once it has a
    /// rate, gone with the app).
    apps: CpuNodes,
    /// DEBT21: `components/<name>/cpu_permille`, the same for the Session
    /// group's rows (the WM, the shell, the privileged apps), by the name
    /// the Processes page shows.
    components: CpuNodes,
    /// DEBT21: the machine's busy share, the Resources page's figure (sampled
    /// on every page). Created at the first sample, so an unmeasured zero
    /// never satisfies a wait, as the apps' and components' are.
    cpu_permille: Option<fuchsia_inspect::UintProperty>,
    node: fuchsia_inspect::Node,
}

/// One Inspect child per name, each with a `cpu_permille`.
struct CpuNodes {
    node: fuchsia_inspect::Node,
    children: HashMap<String, (fuchsia_inspect::Node, fuchsia_inspect::UintProperty)>,
}

impl CpuNodes {
    fn new(parent: &fuchsia_inspect::Node, name: &str) -> Self {
        Self { node: parent.create_child(name), children: HashMap::new() }
    }

    /// Publishes `shares` (a share of the machine by name) and drops every
    /// child not named in it.
    fn set(&mut self, shares: &BTreeMap<String, f32>) {
        use fuchsia_inspect::Property as _;
        self.children.retain(|name, _| shares.contains_key(name));
        for (name, share) in shares {
            let (_, permille) = self.children.entry(name.clone()).or_insert_with(|| {
                let node = self.node.create_child(name);
                let permille = node.create_uint("cpu_permille", 0);
                (node, permille)
            });
            permille.set(cpu_permille(*share));
        }
    }
}

impl UiInspect {
    fn new() -> Self {
        let node = fuchsia_inspect::component::inspector().root().create_child("ui");
        Self {
            apps_listed: node.create_uint("apps_listed", 0),
            last_action: node.create_string("last_action", ""),
            apps: CpuNodes::new(&node, "apps"),
            components: CpuNodes::new(&node, "components"),
            cpu_permille: None,
            node,
        }
    }

    /// The rows changed.
    fn rows(&mut self, c: &Components) {
        use fuchsia_inspect::Property as _;
        self.apps_listed.set(c.apps.len() as u64);
        self.apps.set(&c.apps.iter().filter_map(|r| Some((r.app_id.clone(), r.cpu?))).collect());
        self.components.set(&session_cpu(&c.components));
    }

    /// The machine's CPU was sampled.
    fn machine(&mut self, share: f32) {
        use fuchsia_inspect::Property as _;
        let value = cpu_permille(share);
        match &self.cpu_permille {
            Some(p) => p.set(value),
            None => self.cpu_permille = Some(self.node.create_uint("cpu_permille", value)),
        }
    }

    fn action(&self, text: String) {
        use fuchsia_inspect::Property as _;
        self.last_action.set(&text);
    }
}

/// The Session group's measured rows by the name the Processes page shows;
/// where two share a name, the larger share, so a ceiling check is never
/// satisfied by the quieter one.
fn session_cpu(rows: &[rows::ComponentRow]) -> BTreeMap<String, f32> {
    let mut out = BTreeMap::new();
    for row in rows.iter().filter(|r| r.class == camellia_monitor::classify::Class::Session) {
        let Some(cpu) = row.cpu else { continue };
        let share = out.entry(rows::short_name(&row.name).to_string()).or_insert(cpu);
        *share = share.max(cpu);
    }
    out
}

/// A share of the machine (0..=1) in thousandths, as `ui/apps/*/cpu_permille`
/// publishes it.
fn cpu_permille(share: f32) -> u64 {
    (share.clamp(0.0, 1.0) * 1000.0).round() as u64
}

pub struct MonitorApp {
    core: Core,
    inspect: UiInspect,
    nav: nav_bar::Model,
    pub library: camellia_apps::Library,
    pub resources: Resources,
    pub components: Option<Components>,
    pub unavailable: BTreeSet<Source>,
    pub selected_app: Option<String>,
    /// The app id a Quit or Force Quit is in flight for.
    pub busy: Option<String>,
    pub dialog: Option<Dialog>,
    pub query: String,
    pub sort: SortBy,
    /// The Processes rows open, by principal id; pruned to the rows that
    /// still exist.
    pub expanded: BTreeSet<u64>,
}

impl MonitorApp {
    pub fn page(&self) -> Page {
        self.nav.active_data::<Page>().copied().unwrap_or_default()
    }

    pub fn is_unavailable(&self, s: Source) -> bool {
        self.unavailable.contains(&s)
    }

    /// An app's name from the library, else its id.
    pub fn app_name<'a>(&'a self, app_id: &'a str) -> &'a str {
        self.library.by_id(app_id).map(|e| e.name.as_str()).unwrap_or(app_id)
    }

    fn apply(&mut self, update: Update) {
        let r = &mut self.resources;
        match update {
            Update::Machine { cpu, memory } => {
                if let Some(cpu) = cpu {
                    self.inspect.machine(cpu.total);
                    r.cpu_history.push(cpu.total);
                    r.cpu = Some(cpu);
                }
                if let Some(m) = memory {
                    r.memory_history.push(m.used_fraction());
                    r.memory = Some(m);
                }
            }
            Update::Disk { breakdown, reads_per_s, writes_per_s } => {
                r.disk = Some(breakdown);
                r.disk_reads = reads_per_s;
                r.disk_writes = writes_per_s;
                if reads_per_s.is_some() || writes_per_s.is_some() {
                    r.disk_history
                        .push((reads_per_s.unwrap_or(0.0) + writes_per_s.unwrap_or(0.0)) as f32);
                }
            }
            Update::Network(rows) => {
                if rows.iter().any(|n| n.rx_per_s.is_some() || n.tx_per_s.is_some()) {
                    let total: f64 = rows
                        .iter()
                        .map(|n| n.rx_per_s.unwrap_or(0.0) + n.tx_per_s.unwrap_or(0.0))
                        .sum();
                    r.network_history.push(total as f32);
                }
                r.network = rows;
            }
            Update::Components(c) => {
                let running = |id: &str| c.apps.iter().any(|a| a.app_id == id);
                // A selection whose app has gone is dropped, and so is a
                // question about it (Force Quit?, did not quit); an answer
                // (it could not be ended) stays until read.
                if self.selected_app.as_deref().is_some_and(|id| !running(id)) {
                    self.selected_app = None;
                }
                if let Some(Dialog::ConfirmForceQuit(id) | Dialog::Declined(id)) = &self.dialog
                    && !running(id)
                {
                    self.dialog = None;
                }
                self.expanded.retain(|id| c.components.iter().any(|r| r.id == *id));
                self.inspect.rows(&c);
                self.components = Some(*c);
            }
            Update::Pressure(p) => r.pressure = p,
            Update::Unavailable(s) => {
                self.unavailable.insert(s);
            }
            Update::Batch(updates) => {
                for u in updates {
                    self.apply(u);
                }
            }
        }
    }
}

/// `AppControl.Quit` on the worker: `Ok(declined)`. An app that is no
/// longer running has quit.
async fn quit(app_id: String) -> Result<bool, String> {
    winit_fuchsia_runtime::shell::call_on_worker(move || async move {
        let control = fuchsia_component::client::connect_to_protocol::<fapps::AppControlMarker>()
            .map_err(|e| format!("{e:#}"))?;
        match control.quit(&app_id).await {
            Ok(Ok(declined)) => Ok(declined),
            Ok(Err(fapps::AppControlError::NotRunning)) => Ok(false),
            Ok(Err(e)) => Err(control_error(e)),
            Err(e) => Err(e.to_string()),
        }
    })
    .await
}

async fn force_quit(app_id: String) -> Result<(), String> {
    winit_fuchsia_runtime::shell::call_on_worker(move || async move {
        let control = fuchsia_component::client::connect_to_protocol::<fapps::AppControlMarker>()
            .map_err(|e| format!("{e:#}"))?;
        match control.force_quit(&app_id).await {
            Ok(Ok(())) | Ok(Err(fapps::AppControlError::NotRunning)) => Ok(()),
            Ok(Err(e)) => Err(control_error(e)),
            Err(e) => Err(e.to_string()),
        }
    })
    .await
}

fn control_error(e: fapps::AppControlError) -> String {
    match e {
        fapps::AppControlError::NotLoggedIn => fl!("error-logged-out"),
        fapps::AppControlError::Failed => fl!("error-failed"),
        other => {
            log::warn!("M1: AppControl refused: {other:?}");
            fl!("error-failed")
        }
    }
}

impl Application for MonitorApp {
    type Executor = cosmic::executor::Default;
    type Flags = ();
    type Message = Message;

    const APP_ID: &'static str = "org.camelliadesktop.SystemMonitor";

    fn core(&self) -> &Core {
        &self.core
    }

    fn core_mut(&mut self) -> &mut Core {
        &mut self.core
    }

    fn init(mut core: Core, _flags: ()) -> (Self, Task<Message>) {
        core.set_header_title(fl!("title"));
        let mut nav = nav_bar::Model::default();
        for (page, title, icon) in [
            (Page::Resources, fl!("resources"), "utilities-system-monitor-symbolic"),
            (Page::Apps, fl!("apps"), "application-x-executable-symbolic"),
            (Page::Processes, fl!("processes"), "applications-system-symbolic"),
        ] {
            let entity = nav
                .insert()
                .text(title)
                .icon(cosmic::widget::icon::from_name(icon).size(16))
                .data(page);
            if page == Page::default() {
                entity.activate();
            }
        }
        camellia_apps::watch::start("M1");
        sampler::start(Page::default());
        let app = MonitorApp {
            core,
            inspect: UiInspect::new(),
            nav,
            library: Default::default(),
            resources: Resources {
                cpu: None,
                cpu_history: Ring::new(HISTORY_1S),
                memory: None,
                memory_history: Ring::new(HISTORY_1S),
                pressure: None,
                disk: None,
                disk_reads: None,
                disk_writes: None,
                disk_history: Ring::new(HISTORY_2S),
                network: Vec::new(),
                network_history: Ring::new(HISTORY_2S),
            },
            components: None,
            unavailable: BTreeSet::new(),
            selected_app: None,
            busy: None,
            dialog: None,
            query: String::new(),
            sort: SortBy::default(),
            expanded: BTreeSet::new(),
        };
        (app, Task::none())
    }

    fn nav_model(&self) -> Option<&nav_bar::Model> {
        Some(&self.nav)
    }

    fn on_nav_select(&mut self, id: nav_bar::Id) -> Task<Message> {
        self.nav.activate(id);
        let page = self.page();
        log::info!("M1: page {page:?}");
        sampler::show(page);
        Task::none()
    }

    fn subscription(&self) -> Subscription<Message> {
        Subscription::batch([
            Subscription::run(sampler::events).map(Message::Update),
            Subscription::run(camellia_apps::watch::events).map(Message::Library),
        ])
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Update(u) => self.apply(u),
            Message::Library(mut library) => {
                library.resolve_icons();
                self.library = library;
            }
            Message::SelectApp(id) => self.selected_app = Some(id),
            Message::Quit => {
                let Some(app_id) = self.selected_app.clone() else { return Task::none() };
                if self.busy.is_some() {
                    return Task::none();
                }
                log::info!("M1: Quit {app_id}");
                self.busy = Some(app_id.clone());
                return Task::perform(quit(app_id.clone()), move |result| {
                    cosmic::Action::App(Message::Quitted { app_id, result })
                });
            }
            Message::QuitApp(app_id) => {
                if self.busy.is_some() {
                    return Task::none();
                }
                self.selected_app = Some(app_id);
                return self.update(Message::Quit);
            }
            Message::AskForceQuit => {
                // As Quit: never a second action while one is in flight.
                if self.busy.is_some() {
                    return Task::none();
                }
                if let Some(app_id) = self.selected_app.clone() {
                    self.dialog = Some(Dialog::ConfirmForceQuit(app_id));
                }
            }
            Message::ForceQuit(app_id) => {
                self.dialog = None;
                if self.busy.is_some() {
                    return Task::none();
                }
                log::info!("M1: Force Quit {app_id}");
                self.busy = Some(app_id.clone());
                return Task::perform(force_quit(app_id.clone()), move |result| {
                    cosmic::Action::App(Message::ForceQuitted { app_id, result })
                });
            }
            Message::CloseDialog => self.dialog = None,
            Message::Quitted { app_id, result } => {
                self.busy = None;
                match result {
                    Ok(false) => {
                        log::info!("M1: {app_id} quit");
                        self.inspect.action(format!("quit {app_id}: ok"));
                        self.gone(&app_id);
                    }
                    Ok(true) => {
                        log::info!("M1: {app_id} declined to quit");
                        self.inspect.action(format!("quit {app_id}: declined"));
                        self.dialog = Some(Dialog::Declined(app_id));
                    }
                    Err(why) => {
                        log::warn!("M1: Quit {app_id} failed: {why}");
                        self.inspect.action(format!("quit {app_id}: failed"));
                        self.dialog = Some(Dialog::Failed { app_id, forced: false, why });
                    }
                }
            }
            Message::ForceQuitted { app_id, result } => {
                self.busy = None;
                match result {
                    Ok(()) => {
                        log::info!("M1: {app_id} force-quit");
                        self.inspect.action(format!("force quit {app_id}: ok"));
                        self.gone(&app_id);
                    }
                    Err(why) => {
                        log::warn!("M1: Force Quit {app_id} failed: {why}");
                        self.inspect.action(format!("force quit {app_id}: failed"));
                        self.dialog = Some(Dialog::Failed { app_id, forced: true, why });
                    }
                }
            }
            Message::Query(q) => self.query = q,
            Message::Sort(s) => self.sort = s,
            Message::Toggle(id) => {
                if !self.expanded.remove(&id) {
                    self.expanded.insert(id);
                }
            }
        }
        Task::none()
    }

    fn view(&self) -> Element<'_, Message> {
        match self.page() {
            Page::Apps => pages::apps(self),
            Page::Processes => pages::processes(self),
            Page::Resources => pages::resources(self),
        }
    }

    fn dialog(&self) -> Option<Element<'_, Message>> {
        let dialog = self.dialog.as_ref()?;
        Some(match dialog {
            Dialog::ConfirmForceQuit(app_id) => {
                let name = self.app_name(app_id);
                cosmic::widget::dialog()
                    .title(fl!("force-quit-question", app = name.clone()))
                    .body(fl!("force-quit-body", app = name))
                    .primary_action(
                        button::destructive(fl!("force-quit"))
                            .on_press(Message::ForceQuit(app_id.clone())),
                    )
                    .secondary_action(button::text(fl!("cancel")).on_press(Message::CloseDialog))
                    .into()
            }
            Dialog::Declined(app_id) => {
                let name = self.app_name(app_id);
                cosmic::widget::dialog()
                    .title(fl!("declined", app = name.clone()))
                    .body(fl!("declined-body", app = name))
                    .primary_action(
                        button::destructive(fl!("force-quit"))
                            .on_press(Message::ForceQuit(app_id.clone())),
                    )
                    .secondary_action(button::text(fl!("cancel")).on_press(Message::CloseDialog))
                    .into()
            }
            Dialog::Failed { app_id, forced, why } => {
                let name = self.app_name(app_id);
                cosmic::widget::dialog()
                    .title(if *forced {
                        fl!("force-quit-failed", app = name)
                    } else {
                        fl!("quit-failed", app = name)
                    })
                    .body(why.clone())
                    .primary_action(button::standard(fl!("ok")).on_press(Message::CloseDialog))
                    .into()
            }
        })
    }
}

impl MonitorApp {
    /// An app ended: its row goes now, and the snapshot is read again
    /// rather than waiting out its interval.
    fn gone(&mut self, app_id: &str) {
        if let Some(c) = &mut self.components {
            c.apps.retain(|a| a.app_id != app_id);
            c.components.retain(|r| r.class.app_id() != Some(app_id));
            self.inspect.rows(c);
        }
        if self.selected_app.as_deref() == Some(app_id) {
            self.selected_app = None;
        }
        sampler::refresh();
    }
}

#[fuchsia::main(logging_tags = ["camellia", "camellia_monitor_app"])]
async fn main() -> anyhow::Result<()> {
    log::info!("camellia_monitor_app starting");
    winit_fuchsia_runtime::bootstrap().await?;
    let settings = Settings::default().size(Size::new(960.0, 640.0));
    cosmic::app::run::<MonitorApp>(settings, ())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{cpu_permille, session_cpu};
    use crate::rows::ComponentRow;
    use camellia_monitor::classify::Class;

    fn row(name: &str, class: Class, cpu: Option<f32>) -> ComponentRow {
        ComponentRow { id: 0, name: name.into(), class, memory: 0, cpu, processes: vec![] }
    }

    #[test]
    fn session_cpu_names_session_rows_and_keeps_the_larger_of_a_shared_name() {
        let session = "core/session-manager/session:session";
        let rows = [
            row(&format!("{session}/camellia_wm/shell:launcher"), Class::Session, Some(0.01)),
            row(&format!("{session}/camellia_wm/shell:camellia_panel"), Class::Session, Some(0.0)),
            // Two rows shown as `clock`: the larger is published.
            row(&format!("{session}/a/clock"), Class::Session, Some(0.002)),
            row(&format!("{session}/b/clock"), Class::Session, Some(0.03)),
            // Not measured yet: not published.
            row(&format!("{session}/camellia_wm/settings:settings"), Class::Session, None),
            // Not the session's.
            row("core/network/netstack", Class::System, Some(0.2)),
            row(
                &format!("{session}/user:session/elements:org.x.App"),
                Class::App("org.x.App".into()),
                Some(0.5),
            ),
        ];
        let got = session_cpu(&rows);
        assert_eq!(
            got.into_iter().collect::<Vec<_>>(),
            vec![
                ("camellia_panel".to_string(), 0.0),
                ("clock".to_string(), 0.03),
                ("launcher".to_string(), 0.01),
            ]
        );
    }

    #[test]
    fn cpu_permille_is_thousandths_of_the_machine() {
        assert_eq!(cpu_permille(0.0), 0);
        assert_eq!(cpu_permille(0.25), 250);
        assert_eq!(cpu_permille(0.0004), 0);
        assert_eq!(cpu_permille(0.0006), 1);
        assert_eq!(cpu_permille(1.0), 1000);
        assert_eq!(cpu_permille(1.5), 1000);
    }
}
