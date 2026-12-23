// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! §5.1: the sources, sampled on the runtime's fasync worker (FIDL and
//! Zircon handles live there; iced's tokio cannot await them). Only what
//! the page on screen needs is read, on §5.1's intervals, and nothing while
//! the window is parked (minimized, another workspace): the loop then waits
//! for the window to come back, with no timer armed. Results cross to iced
//! as [`Update`]s over one channel, the clock applet's shape.
//!
//! One loop of one-second ticks, counted from the moment a page is shown:
//!
//! | page      | every tick      | even ticks (and tick 1)      | every 5th tick |
//! |-----------|-----------------|------------------------------|----------------|
//! | Resources | CPU, memory     | Fxfs and netstack (Inspect)  |                |
//! | Apps      |                 | job walk; frames, buffers    | snapshot       |
//! | Processes |                 | job and process walk         | snapshot       |
//!
//! Tick 1 gives each rate its second reading a second after the page opens
//! rather than two. Memory pressure is pushed (one watcher, always), and so
//! is the logged-in account.
//!
//! §7's budget for the snapshot is memory_monitor2's own CPU, which the
//! sampler measures around each request (its jobs' `cpu_time` before and
//! after, `snapshot_cpu_us`); a snapshot over [`SNAPSHOT_BUDGET_NS`] moves
//! the snapshot to every [`SLOW_SNAPSHOT_TICKS`]th tick, logged, until one
//! is within it again.
//!
//! The synchronous work -- the job walks and decoding the snapshot -- runs
//! on one thread of the sampler's own ([`Offload`]), never on the worker,
//! which also presents the window and delivers its input (§10.7).
//!
//! A source that fails before it ever answered is not routed in this build:
//! the page says so, for good. One that fails after answering is tried again
//! later ([`Health`]: 2 s, doubling, at most a minute), reconnected, and
//! the page keeps its last reading meanwhile.

use crate::rows::{self, Components};
use camellia_l10n::fl;
use camellia_monitor::cpu::{CpuSample, CpuUsage, system_usage};
use camellia_monitor::disk::{DiskBreakdown, read_fxfs};
use camellia_monitor::graphics::{AppGraphics, by_owner, read_app, read_sysmem};
use camellia_monitor::health::{Failure, Health};
use camellia_monitor::memory::MemoryBreakdown;
use camellia_monitor::network::read_netstack;
use camellia_monitor::rate::Rates;
use camellia_monitor::snapshot::Snapshot;
use camellia_monitor::{apps, selectors, snapshot};
use cosmic::iced::futures::channel::mpsc;
use cosmic::iced::futures::{Stream, StreamExt};
use diagnostics_reader::{ArchiveReader, RetryConfig};
use fidl::endpoints::DiscoverableProtocolMarker;
use fidl_fuchsia_diagnostics as fdiagnostics;
use fidl_fuchsia_kernel as fkernel;
use fidl_fuchsia_memory_attribution_plugin as fplugin;
use fidl_fuchsia_memorypressure as fpressure;
use fuchsia_async as fasync;
use fuchsia_async::TimeoutExt as _;
use fuchsia_component::client::connect_to_protocol;
use fuchsia_inspect::{HistogramProperty, NumericProperty, Property};
use futures::{AsyncReadExt as _, FutureExt as _, select};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use zx::Task as _;

/// The page on screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Page {
    Apps,
    Processes,
    /// The first page shown.
    #[default]
    Resources,
}

/// A source the platform did not give the monitor (a non-eng build, a
/// hermetic realm), named on the page that needs it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Source {
    /// `fuchsia.kernel.Stats`: CPU and memory totals.
    Kernel,
    /// `RootJobForInspect`: CPU per component.
    Tasks,
    /// memory_monitor2: memory per component, and the component list.
    Attribution,
    /// ArchiveAccessor: frames, graphics memory, disk, network.
    Inspect,
    /// `fuchsia.memorypressure.Provider`.
    Pressure,
}

impl Source {
    /// What it gives, for the log.
    pub fn describe(self) -> &'static str {
        match self {
            Source::Kernel => "CPU and memory totals",
            Source::Tasks => "CPU per component",
            Source::Attribution => "memory per component",
            Source::Inspect => "presents, graphics memory, disk and network",
            Source::Pressure => "memory pressure",
        }
    }

    /// The same, as the pages show it.
    pub fn label(self) -> String {
        match self {
            Source::Kernel => fl!("source-kernel"),
            Source::Tasks => fl!("source-tasks"),
            Source::Attribution => fl!("source-attribution"),
            Source::Inspect => fl!("source-inspect"),
            Source::Pressure => fl!("source-pressure"),
        }
    }
}

pub use camellia_monitor::pressure::Pressure;

#[derive(Clone, Debug, PartialEq)]
pub struct NetRow {
    pub name: String,
    pub rx_per_s: Option<f64>,
    pub tx_per_s: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Update {
    /// `cpu` is `None` on a tick with no earlier reading to compare with;
    /// memory is a reading of its own and comes at once.
    Machine {
        cpu: Option<CpuUsage>,
        memory: Option<MemoryBreakdown>,
    },
    Disk {
        breakdown: DiskBreakdown,
        reads_per_s: Option<f64>,
        writes_per_s: Option<f64>,
    },
    Network(Vec<NetRow>),
    Components(Box<Components>),
    /// `None`: not known (before the first answer, or the provider went).
    Pressure(Option<Pressure>),
    Unavailable(Source),
    /// One tick's updates together: one redraw, not one per source.
    Batch(Vec<Update>),
}

fn inbox() -> &'static Mutex<Option<mpsc::UnboundedReceiver<Update>>> {
    static RX: OnceLock<Mutex<Option<mpsc::UnboundedReceiver<Update>>>> = OnceLock::new();
    RX.get_or_init(|| Mutex::new(None))
}

/// What the UI tells the sampler.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Command {
    /// The page on screen changed.
    Show(Page),
    /// Read the components again now (an app ended).
    Refresh,
}

fn commands() -> &'static Mutex<Option<mpsc::UnboundedSender<Command>>> {
    static TX: OnceLock<Mutex<Option<mpsc::UnboundedSender<Command>>>> = OnceLock::new();
    TX.get_or_init(|| Mutex::new(None))
}

fn command(c: Command) {
    if let Some(tx) = commands().lock().unwrap().as_ref() {
        let _ = tx.unbounded_send(c);
    }
}

/// The updates, for `Subscription::run`. Borrows the receiver on each poll
/// (the runtime's pattern), so a recreated subscription loses nothing.
pub fn events() -> impl Stream<Item = Update> + Send {
    cosmic::iced::futures::stream::poll_fn(|cx| {
        let mut guard = match inbox().lock() {
            Ok(g) => g,
            Err(_) => return std::task::Poll::Ready(None),
        };
        match guard.as_mut() {
            Some(rx) => rx.poll_next_unpin(cx),
            None => std::task::Poll::Pending,
        }
    })
}

/// The page on screen changed.
pub fn show(page: Page) {
    command(Command::Show(page));
}

/// Read the snapshot again at once: an app ended, and its row must not
/// come back from a snapshot taken before it did.
pub fn refresh() {
    command(Command::Refresh);
}

/// Starts the sampler on `page`. Idempotent.
pub fn start(page: Page) {
    static STARTED: OnceLock<()> = OnceLock::new();
    if STARTED.set(()).is_err() {
        return;
    }
    let (tx, rx) = mpsc::unbounded();
    *inbox().lock().unwrap() = Some(rx);
    let (command_tx, command_rx) = mpsc::unbounded();
    *commands().lock().unwrap() = Some(command_tx);
    let started = winit_fuchsia_runtime::shell::run_on_worker(move || async move {
        let shown = winit_fuchsia_runtime::visibility::watch_main_window();
        let account = std::sync::Arc::new(Mutex::new(None));
        let sampler = Sampler::new(tx.clone(), account.clone());
        futures::future::join3(
            sampler.run(page, command_rx, shown),
            watch_pressure(tx),
            watch_account(account),
        )
        .await;
    });
    if let Err(e) = started {
        log::warn!("M1: the sampler could not start: {e}");
    }
}

/// §5.1's Inspect: how often and how long, so the budgets (§7) are watched
/// on a real system.
struct Metrics {
    _node: fuchsia_inspect::Node,
    samples_total: fuchsia_inspect::UintProperty,
    snapshot_ms: fuchsia_inspect::UintExponentialHistogramProperty,
    snapshot_cpu_us: fuchsia_inspect::UintExponentialHistogramProperty,
    snapshot_interval_s: fuchsia_inspect::UintProperty,
    walk_us: fuchsia_inspect::UintExponentialHistogramProperty,
    accessor_ms: fuchsia_inspect::UintExponentialHistogramProperty,
}

impl Metrics {
    fn new() -> Self {
        let node = fuchsia_inspect::component::inspector().root().create_child("monitor");
        let histogram = |name: &str, initial_step| {
            node.create_uint_exponential_histogram(
                name,
                fuchsia_inspect::ExponentialHistogramParams {
                    floor: 0,
                    initial_step,
                    step_multiplier: 2,
                    buckets: 12,
                },
            )
        };
        Self {
            samples_total: node.create_uint("samples_total", 0),
            snapshot_ms: histogram("snapshot_ms", 5),
            snapshot_cpu_us: histogram("snapshot_cpu_us", 1000),
            snapshot_interval_s: node.create_uint("snapshot_interval_s", SNAPSHOT_TICKS),
            walk_us: histogram("walk_us", 100),
            accessor_ms: histogram("accessor_ms", 2),
            _node: node,
        }
    }
}

/// §7: memory_monitor2's CPU per snapshot.
pub const SNAPSHOT_BUDGET_NS: i64 = 50_000_000;
pub const SNAPSHOT_TICKS: u64 = 5;
pub const SLOW_SNAPSHOT_TICKS: u64 = 10;
/// The component whose CPU the budget counts.
const MEMORY_MONITOR_MONIKER: &str = "core/memory_monitor2";

fn now_ns() -> i64 {
    zx::MonotonicInstant::get().into_nanos()
}

/// How long memory_monitor2 has to write a snapshot, and how much it may
/// write; a stalled or runaway source costs one try, not the sampler.
const SNAPSHOT_TIMEOUT_S: i64 = 10;
const SNAPSHOT_MAX_BYTES: u64 = 16 * 1024 * 1024;

/// One protocol: connected when first needed and again after a failure.
struct Link<M: DiscoverableProtocolMarker> {
    proxy: Option<M::Proxy>,
    health: Health,
}

impl<M: DiscoverableProtocolMarker> Link<M>
where
    M::Proxy: Clone,
{
    fn new() -> Self {
        Self { proxy: None, health: Health::default() }
    }

    /// The proxy to call now: `Ok(None)` while waiting to try again or
    /// given up; `Err` when it has just been given up (report it).
    fn get(&mut self, now_ns: i64) -> Result<Option<M::Proxy>, anyhow::Error> {
        if !self.health.ready(now_ns) {
            return Ok(None);
        }
        if self.proxy.is_none() {
            match connect_to_protocol::<M>() {
                Ok(p) => self.proxy = Some(p),
                // What `Health` decides, as for a failed call: given up only
                // if the source never answered; otherwise tried again later.
                Err(e) => match self.health.failed(now_ns, true) {
                    Failure::Gone => return Err(e),
                    Failure::Retry(after_s) => {
                        log::warn!("M1: reconnecting failed ({e:#}); again in {after_s} s");
                        return Ok(None);
                    }
                },
            }
        }
        Ok(self.proxy.clone())
    }

    fn ok(&mut self) {
        self.health.ok();
    }

    /// A call failed: drop the connection (the next try opens a new one)
    /// and say whether the source is now gone for good.
    fn failed(&mut self, now_ns: i64, route_check: bool, source: Source, why: &str) -> bool {
        self.proxy = None;
        match self.health.failed(now_ns, route_check) {
            Failure::Gone => true,
            Failure::Retry(after_s) => {
                log::warn!("M1: {} failed ({why}); trying again in {after_s} s", source.describe());
                false
            }
        }
    }
}

/// The sampler's own thread for synchronous work: the job walks and the
/// snapshot's decoding (§7), off the worker. One thread for the app's life,
/// not one per call (`fasync::unblock` spawns one each time).
struct Offload {
    tx: Option<std::sync::mpsc::Sender<Box<dyn FnOnce() + Send>>>,
}

impl Offload {
    fn new() -> Self {
        let (tx, rx) = std::sync::mpsc::channel::<Box<dyn FnOnce() + Send>>();
        let spawned = std::thread::Builder::new().name("m1-sampler".into()).spawn(move || {
            for job in rx {
                job();
            }
        });
        match spawned {
            Ok(_) => Self { tx: Some(tx) },
            Err(e) => {
                log::warn!("M1: no sampler thread ({e}); its work runs on the worker");
                Self { tx: None }
            }
        }
    }

    async fn run<T: Send + 'static>(&self, f: impl FnOnce() -> T + Send + 'static) -> T {
        let Some(tx) = &self.tx else { return f() };
        let (reply, answer) = futures::channel::oneshot::channel();
        let job: Box<dyn FnOnce() + Send> = Box::new(move || {
            let _ = reply.send(f());
        });
        if let Err(std::sync::mpsc::SendError(job)) = tx.send(job) {
            // The thread is gone; never with panic=abort, but do the work.
            job();
        }
        // The job always replies before it is dropped.
        answer.await.expect("the sampler thread dropped a job")
    }
}

/// What a tick reads. Pure, so the schedule is tested.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Due {
    pub machine: bool,
    pub disk_and_network: bool,
    pub walk: bool,
    pub processes: bool,
    pub graphics: bool,
    pub snapshot: bool,
}

/// What tick `tick` of `page` reads, the snapshot every `snapshot_ticks`.
///
/// Resources' readings (machine CPU and memory, disk, network) are taken on
/// every page, so its charts keep recording; each page adds its own.
pub fn due(page: Page, tick: u64, snapshot_ticks: u64) -> Due {
    let often = tick % 2 == 0 || tick == 1;
    let snapshot = tick % snapshot_ticks.max(1) == 0;
    let resources = Due { machine: true, disk_and_network: often, ..Due::default() };
    match page {
        Page::Resources => resources,
        Page::Apps => Due { walk: often, graphics: often, snapshot, ..resources },
        Page::Processes => Due { walk: often, processes: often, snapshot, ..resources },
    }
}

/// A tick after an app ended: the snapshot is read now, and the page's
/// rows rebuilt, whichever tick it is.
pub fn refreshed(page: Page, due: Due) -> Due {
    match page {
        Page::Resources => due,
        Page::Apps => Due { snapshot: true, walk: true, graphics: true, ..due },
        Page::Processes => Due { snapshot: true, walk: true, processes: true, ..due },
    }
}

struct Sampler {
    out: mpsc::UnboundedSender<Update>,
    account: std::sync::Arc<Mutex<Option<String>>>,
    stats: Link<fkernel::StatsMarker>,
    root_job: Option<Arc<zx::Job>>,
    tried_root_job: bool,
    memory_monitor: Link<fplugin::MemoryMonitorMarker>,
    accessor: Link<fdiagnostics::ArchiveAccessorMarker>,
    offload: Offload,
    /// This tick's updates, sent together at its end.
    pending: Vec<Update>,
    cores: usize,
    cpu_prev: Option<CpuSample>,
    cpu: CpuUsage,
    job_ns: HashMap<u64, i64>,
    process_ns: HashMap<u64, i64>,
    jobs: Rates<u64>,
    processes: Rates<u64>,
    snapshot: Option<Snapshot>,
    snapshot_ticks: u64,
    /// memory_monitor2's jobs for the budget, and the koids they were found
    /// for: found again when the snapshot names others (it restarted).
    memory_monitor_jobs: Option<(Vec<u64>, Arc<Vec<zx::Job>>)>,
    apps: Vec<apps::AppUsage>,
    graphics: HashMap<String, AppGraphics>,
    /// sysmem's buffers by app id; `None` until sysmem's tree is read.
    graphics_bytes: Option<HashMap<String, u64>>,
    frames: Rates<String>,
    disk_ops: Rates<bool>,
    network: Rates<(u64, bool)>,
    metrics: Metrics,
}

impl Sampler {
    fn new(
        out: mpsc::UnboundedSender<Update>,
        account: std::sync::Arc<Mutex<Option<String>>>,
    ) -> Self {
        Self {
            out,
            account,
            stats: Link::new(),
            root_job: None,
            tried_root_job: false,
            memory_monitor: Link::new(),
            accessor: Link::new(),
            offload: Offload::new(),
            pending: Vec::new(),
            cores: 0,
            cpu_prev: None,
            cpu: CpuUsage::default(),
            job_ns: HashMap::new(),
            process_ns: HashMap::new(),
            jobs: Rates::new(),
            processes: Rates::new(),
            snapshot: None,
            snapshot_ticks: SNAPSHOT_TICKS,
            memory_monitor_jobs: None,
            apps: Vec::new(),
            graphics: HashMap::new(),
            graphics_bytes: None,
            frames: Rates::new(),
            disk_ops: Rates::new(),
            network: Rates::new(),
            metrics: Metrics::new(),
        }
    }

    /// Queued for the end of the tick ([`Sampler::flush`]).
    fn send(&mut self, update: Update) {
        self.pending.push(update);
    }

    fn flush(&mut self) {
        let update = match self.pending.len() {
            0 => return,
            1 => self.pending.pop().expect("one update"),
            _ => Update::Batch(std::mem::take(&mut self.pending)),
        };
        let _ = self.out.unbounded_send(update);
    }

    fn unavailable(&mut self, source: Source, why: impl std::fmt::Display) {
        log::warn!("M1: {} unavailable: {why}", source.describe());
        self.send(Update::Unavailable(source));
    }

    async fn run(
        mut self,
        mut page: Page,
        mut commands: mpsc::UnboundedReceiver<Command>,
        shown_rx: mpsc::UnboundedReceiver<bool>,
    ) {
        // The watch answers with the state now before any change: take it,
        // so it does not end the first tick's wait early. A closed watch
        // (never, while the runtime lives) leaves the window shown.
        let mut shown_rx = shown_rx.fuse();
        let mut shown = shown_rx.next().await.unwrap_or(true);
        let mut tick = 0u64;
        let mut refresh = false;
        loop {
            if !shown {
                // Parked: no timer. Rates restart when sampling does, so the
                // first interval does not span the pause.
                select! {
                    c = commands.next() => match c {
                        Some(Command::Show(p)) => page = p,
                        Some(Command::Refresh) => refresh = true,
                        None => return,
                    },
                    // A closed watch (never, while the runtime lives) leaves
                    // the window shown, as at the start: never parked for good.
                    s = shown_rx.next() => shown = s.unwrap_or(true),
                }
                if shown {
                    log::info!("M1: shown again; sampling {page:?}");
                    self.reset();
                    tick = 0;
                }
                continue;
            }
            let mut due = due(page, tick, self.snapshot_ticks);
            if std::mem::take(&mut refresh) {
                due = refreshed(page, due);
            }
            self.sample(due).await;
            tick += 1;
            // One deadline per tick: a message that changes nothing goes
            // back to waiting for it, rather than starting the next tick.
            let deadline =
                fasync::MonotonicInstant::after(fasync::MonotonicDuration::from_seconds(1));
            loop {
                let timer = fasync::Timer::new(deadline).fuse();
                futures::pin_mut!(timer);
                select! {
                    _ = timer => break,
                    c = commands.next() => match c {
                        // The page's own rates restart; Resources' carry on,
                        // as its charts do.
                        Some(Command::Show(p)) if p != page => {
                            page = p;
                            self.reset_page();
                            tick = 0;
                            break;
                        }
                        Some(Command::Show(_)) => {}
                        // The next tick reads the snapshot; the cadence and
                        // the rates carry on.
                        Some(Command::Refresh) => refresh = true,
                        None => return,
                    },
                    s = shown_rx.next() => match s {
                        Some(false) => {
                            log::info!("M1: parked; sampling stops");
                            shown = false;
                            break;
                        }
                        Some(true) | None => {}
                    },
                }
            }
        }
    }

    fn reset(&mut self) {
        self.cpu_prev = None;
        self.disk_ops.reset();
        self.network.reset();
        self.reset_page();
    }

    /// Each app's processes, by koid, from the snapshot (the principals of
    /// its monikers): whose sysmem buffers are whose.
    fn process_owners(&self) -> HashMap<u64, String> {
        let Some(snapshot) = &self.snapshot else { return HashMap::new() };
        let mut out = HashMap::new();
        for app in &self.apps {
            for p in snapshot.principals.iter().filter(|p| {
                app.monikers
                    .iter()
                    .any(|m| m.trim_start_matches('/') == p.name.trim_start_matches('/'))
            }) {
                for process in &p.processes {
                    out.insert(process.koid, app.app_id.clone());
                }
            }
        }
        out
    }

    /// The rates only the Apps and Processes pages read.
    fn reset_page(&mut self) {
        self.jobs.reset();
        self.processes.reset();
        self.frames.reset();
    }

    async fn sample(&mut self, due: Due) {
        self.metrics.samples_total.add(1);
        if due.machine {
            self.sample_machine().await;
        }
        let snapshot = due.snapshot || (self.snapshot.is_none() && (due.walk || due.graphics));
        if snapshot || due.walk {
            // Before the snapshot: the budget measures memory_monitor2's
            // jobs, which the root job reaches.
            self.ensure_root_job().await;
        }
        if snapshot {
            self.sample_snapshot().await;
        }
        if due.walk {
            self.sample_walk(due.processes).await;
        }
        let mut inspect = Vec::new();
        if due.disk_and_network {
            inspect.extend(selectors::fxfs());
            inspect.extend(selectors::netstack());
        }
        if due.graphics {
            inspect.extend(selectors::sysmem());
            for app in &self.apps {
                for moniker in &app.monikers {
                    selectors::app(moniker, &mut inspect);
                }
            }
        }
        if !inspect.is_empty() {
            self.sample_inspect(inspect, due).await;
        }
        if due.walk || due.graphics {
            if let Some(snapshot) = &self.snapshot {
                let components = rows::build(
                    snapshot,
                    &self.apps,
                    &self.jobs,
                    due.processes.then_some(&self.processes),
                    self.cores,
                    &self.graphics,
                    &self.frames,
                    self.graphics_bytes.as_ref(),
                );
                self.send(Update::Components(Box::new(components)));
            }
        }
        self.flush();
    }

    async fn sample_machine(&mut self) {
        let now = now_ns();
        let stats = match self.stats.get(now) {
            Ok(Some(s)) => s,
            Ok(None) => return,
            Err(e) => return self.unavailable(Source::Kernel, e),
        };
        let (cpu, memory) = futures::join!(stats.get_cpu_stats(), stats.get_memory_stats());
        let cpu = match cpu {
            Ok(c) => {
                self.stats.ok();
                c
            }
            Err(e) => {
                // The first reading after a retry starts the rates afresh
                // rather than averaging over the outage.
                self.cpu_prev = None;
                if self.stats.failed(now, true, Source::Kernel, &e.to_string()) {
                    self.unavailable(Source::Kernel, e);
                }
                return;
            }
        };
        self.cores = cpu.actual_num_cpus as usize;
        let sample = CpuSample::from_stats(now_ns(), &cpu);
        let compared =
            self.cpu_prev.as_ref().is_some_and(|prev| system_usage(prev, &sample, &mut self.cpu));
        self.cpu_prev = Some(sample);
        let memory = match memory {
            Ok(m) => Some(MemoryBreakdown::from_stats(&m)),
            Err(e) => {
                log::warn!("M1: GetMemoryStats failed: {e}");
                None
            }
        };
        if compared || memory.is_some() {
            let cpu = compared.then(|| self.cpu.clone());
            self.send(Update::Machine { cpu, memory });
        }
    }

    /// §4.1: memory_monitor2's abridged snapshot, through the model.
    async fn sample_snapshot(&mut self) {
        let now = now_ns();
        let monitor = match self.memory_monitor.get(now) {
            Ok(Some(m)) => m,
            Ok(None) => return,
            Err(e) => return self.unavailable(Source::Attribution, e),
        };
        let started = now_ns();
        let cpu_before = self.memory_monitor_cpu_ns().await;
        let (local, remote) = zx::Socket::create_stream();
        let read = async {
            monitor.get_abridged_snapshot(remote).map_err(|e| e.to_string())?;
            let mut bytes = Vec::new();
            fasync::Socket::from_socket(local)
                .take(SNAPSHOT_MAX_BYTES + 1)
                .read_to_end(&mut bytes)
                .await
                .map_err(|e| e.to_string())?;
            Ok::<_, String>(bytes)
        }
        .map(|r| r.map_err(|e| (e, true)))
        .on_timeout(fasync::MonotonicDuration::from_seconds(SNAPSHOT_TIMEOUT_S), || {
            Err((format!("no snapshot within {SNAPSHOT_TIMEOUT_S} s"), false))
        });
        let bytes = match read.await {
            // A peer that closes without writing is a route with no server.
            Ok(b) if b.is_empty() => Err(("an empty snapshot".to_string(), true)),
            Ok(b) if b.len() as u64 > SNAPSHOT_MAX_BYTES => {
                Err((format!("a snapshot over {SNAPSHOT_MAX_BYTES} bytes"), false))
            }
            other => other,
        };
        let bytes = match bytes {
            Ok(b) => b,
            Err((why, route_check)) => {
                if self.memory_monitor.failed(now, route_check, Source::Attribution, &why) {
                    self.unavailable(Source::Attribution, why);
                }
                return;
            }
        };
        if let (Some(before), Some(after)) = (cpu_before, self.memory_monitor_cpu_ns().await) {
            self.budget(after - before);
        }
        let summary =
            self.offload.run(move || snapshot::decode(&bytes).and_then(snapshot::summarize)).await;
        match summary {
            Ok(s) => {
                self.memory_monitor.ok();
                self.apps = apps::apps(&s);
                self.snapshot = Some(s);
            }
            Err(e) => log::warn!("M1: a snapshot was refused: {e:#}"),
        }
        self.metrics.snapshot_ms.insert(((now_ns() - started) / 1_000_000).max(0) as u64);
        self.find_memory_monitor_jobs().await;
    }

    /// One snapshot cost memory_monitor2 `cpu_ns`: record it, and move the
    /// interval if it crossed the budget either way.
    fn budget(&mut self, cpu_ns: i64) {
        self.metrics.snapshot_cpu_us.insert((cpu_ns / 1000).max(0) as u64);
        let ticks = snapshot_ticks_after(cpu_ns);
        if ticks != self.snapshot_ticks {
            log::warn!(
                "M1: a snapshot cost memory_monitor2 {} ms of CPU (budget {} ms): one every {ticks} s",
                cpu_ns / 1_000_000,
                SNAPSHOT_BUDGET_NS / 1_000_000
            );
            self.snapshot_ticks = ticks;
            self.metrics.snapshot_interval_s.set(ticks);
        }
    }

    /// memory_monitor2's CPU so far: its jobs' `cpu_time`, summed.
    async fn memory_monitor_cpu_ns(&self) -> Option<i64> {
        let (_, jobs) = self.memory_monitor_jobs.as_ref().filter(|(_, j)| !j.is_empty())?;
        let jobs = jobs.clone();
        let cpu = self
            .offload
            .run(move || {
                jobs.iter().filter_map(|j| j.get_runtime_info().ok()).map(|i| i.cpu_time).sum()
            })
            .await;
        Some(cpu)
    }

    /// memory_monitor2's jobs (the snapshot names them; the root job reaches
    /// them), for the budget: found when the snapshot first names them and
    /// again whenever it names others (memory_monitor2 restarted).
    async fn find_memory_monitor_jobs(&mut self) {
        let (Some(snapshot), Some(root)) = (&self.snapshot, &self.root_job) else { return };
        let mut koids = snapshot
            .principals
            .iter()
            .find(|p| p.name.trim_start_matches('/') == MEMORY_MONITOR_MONIKER)
            .map(|p| p.jobs.clone())
            .unwrap_or_default();
        koids.sort_unstable();
        if self.memory_monitor_jobs.as_ref().is_some_and(|(known, _)| *known == koids) {
            return;
        }
        let root = root.clone();
        let wanted = koids.clone();
        let found = self
            .offload
            .run(move || {
                let mut found = Vec::new();
                find_jobs(&root, &wanted, &mut found);
                found
            })
            .await;
        log::info!("M1: memory_monitor2's CPU is measured over {} job(s)", found.len());
        self.memory_monitor_jobs = Some((koids, Arc::new(found)));
    }

    /// §4.2: every job's (and, for the Processes page, every process's)
    /// `cpu_time`, from the root job down.
    /// `RootJobForInspect`, asked for once: a handle, which outlives the
    /// connection.
    async fn ensure_root_job(&mut self) {
        if self.root_job.is_some() || self.tried_root_job {
            return;
        }
        self.tried_root_job = true;
        let root = match connect_to_protocol::<fkernel::RootJobForInspectMarker>() {
            Ok(p) => p.get().await.map_err(anyhow::Error::from),
            Err(e) => Err(e),
        };
        match root {
            Ok(job) => self.root_job = Some(Arc::new(job)),
            Err(e) => self.unavailable(Source::Tasks, format!("{e:#}")),
        }
    }

    async fn sample_walk(&mut self, with_processes: bool) {
        let Some(root) = self.root_job.clone() else { return };
        let started = now_ns();
        let mut job_ns = std::mem::take(&mut self.job_ns);
        let mut process_ns = std::mem::take(&mut self.process_ns);
        let (job_ns, process_ns) = self
            .offload
            .run(move || {
                job_ns.clear();
                process_ns.clear();
                walk(&root, &mut job_ns, with_processes.then_some(&mut process_ns));
                (job_ns, process_ns)
            })
            .await;
        self.job_ns = job_ns;
        self.process_ns = process_ns;
        let at = now_ns();
        self.metrics.walk_us.insert(((at - started) / 1000).max(0) as u64);
        self.jobs.update(at, self.job_ns.iter().map(|(&k, &v)| (k, v.max(0) as u64)));
        if with_processes {
            self.processes.update(at, self.process_ns.iter().map(|(&k, &v)| (k, v.max(0) as u64)));
        }
    }

    /// One ArchiveAccessor read for everything due: Fxfs and netstack, and
    /// the apps' frame and buffer counters.
    async fn sample_inspect(&mut self, selectors: Vec<String>, due: Due) {
        let now = now_ns();
        let accessor = match self.accessor.get(now) {
            Ok(Some(a)) => a,
            Ok(None) => return,
            Err(e) => return self.unavailable(Source::Inspect, e),
        };
        // An accessor with no source answers a read with no data, not an
        // error: until it has answered, ask it whether anything serves it.
        if !self.accessor.health.worked() {
            if let Err(e) = accessor.wait_for_ready().await {
                if self.accessor.failed(now, true, Source::Inspect, &e.to_string()) {
                    self.unavailable(Source::Inspect, e);
                }
                return;
            }
        }
        let started = now_ns();
        let mut reader = ArchiveReader::inspect();
        reader
            .with_archive(accessor)
            .retry(RetryConfig::never())
            .with_timeout(fasync::MonotonicDuration::from_seconds(2))
            .add_selectors(selectors.into_iter());
        let data = match reader.snapshot().await {
            Ok(d) => {
                self.accessor.ok();
                d
            }
            Err(e) => {
                // A read that fails (a timeout under load, a hung app) says
                // nothing about the route, which `wait_for_ready` checked.
                self.accessor.failed(now, false, Source::Inspect, &e.to_string());
                return;
            }
        };
        let at = now_ns();
        self.metrics.accessor_ms.insert(((at - started) / 1_000_000).max(0) as u64);

        // Each source's moniker, once.
        let monikers: Vec<String> = data
            .iter()
            .map(|d| d.moniker.to_string().trim_start_matches('/').to_string())
            .collect();
        let from = |moniker: &'static str| {
            data.iter()
                .zip(&monikers)
                .filter(move |(_, m)| m.as_str() == moniker)
                .filter_map(|(d, _)| d.payload.as_ref())
        };
        if due.disk_and_network {
            let fxfs = from(selectors::FXFS_MONIKER).find_map(read_fxfs);
            if let Some(reading) = fxfs {
                self.disk_ops.update(at, [(true, reading.read_ops), (false, reading.write_ops)]);
                let volume = self
                    .account
                    .lock()
                    .unwrap()
                    .as_deref()
                    .map(camellia_session_client::volume_name);
                self.send(Update::Disk {
                    breakdown: camellia_monitor::disk::breakdown(&reading, volume.as_deref()),
                    reads_per_s: self.disk_ops.has_rate(&true).then(|| self.disk_ops.rate(&true)),
                    writes_per_s: self
                        .disk_ops
                        .has_rate(&false)
                        .then(|| self.disk_ops.rate(&false)),
                });
            }
            let interfaces: Vec<_> =
                from(selectors::NETSTACK_MONIKER).flat_map(read_netstack).collect();
            self.network.update(
                at,
                interfaces
                    .iter()
                    .flat_map(|i| [((i.id, true), i.rx_bytes), ((i.id, false), i.tx_bytes)]),
            );
            let rate = |key| self.network.has_rate(&key).then(|| self.network.rate(&key));
            let rows = interfaces
                .iter()
                .map(|i| NetRow {
                    name: i.name.clone(),
                    rx_per_s: rate((i.id, true)),
                    tx_per_s: rate((i.id, false)),
                })
                .collect();
            self.send(Update::Network(rows));
        }
        if due.graphics {
            self.graphics.clear();
            for app in &self.apps {
                let roots: Vec<_> = data
                    .iter()
                    .zip(&monikers)
                    .filter(|(_, m)| app.monikers.iter().any(|a| a.trim_start_matches('/') == *m))
                    .filter_map(|(d, _)| d.payload.as_ref())
                    .collect();
                if !roots.is_empty() {
                    self.graphics.insert(app.app_id.clone(), read_app(roots));
                }
            }
            self.frames
                .update(at, self.graphics.iter().map(|(k, g)| (k.clone(), g.presents_total)));
            let sysmem = from(selectors::SYSMEM_MONIKER).next().map(read_sysmem);
            self.graphics_bytes = sysmem.map(|collections| {
                let owners = self.process_owners();
                by_owner(&collections, |koid| owners.get(&koid).cloned())
            });
        }
    }
}

/// Every job's `cpu_time` by koid under `job`, and every process's when
/// `processes` is given. A task that ended since its parent was listed is
/// skipped.
fn walk(
    job: &zx::Job,
    jobs: &mut HashMap<u64, i64>,
    mut processes: Option<&mut HashMap<u64, i64>>,
) {
    let Ok(koid) = job.koid() else { return };
    if let Ok(info) = job.get_runtime_info() {
        jobs.insert(koid.raw_koid(), info.cpu_time);
    }
    if let Some(out) = processes.as_deref_mut() {
        for p in job.processes().unwrap_or_default() {
            if let Ok(handle) = job.get_child(&p, zx::Rights::SAME_RIGHTS) {
                if let Ok(info) = zx::Process::from(handle).get_runtime_info() {
                    out.insert(p.raw_koid(), info.cpu_time);
                }
            }
        }
    }
    for child in job.children().unwrap_or_default() {
        if let Ok(handle) = job.get_child(&child, zx::Rights::SAME_RIGHTS) {
            walk(&zx::Job::from(handle), jobs, processes.as_deref_mut());
        }
    }
}

/// The logged-in account, for the Disk card's "You" (its own volume); the
/// others are summed. Without the route every account's volume is summed.
async fn watch_account(account: std::sync::Arc<Mutex<Option<String>>>) {
    let mut watch = match camellia_session_client::AccountWatch::connect() {
        Ok(w) => w,
        Err(e) => {
            log::warn!("M1: no SessionObserver ({e:#}); the Disk card sums every account");
            return;
        }
    };
    while let Some(next) = watch.next().await {
        *account.lock().unwrap() = next.map(|a| a.id);
    }
}

/// §7: the snapshot interval after one that cost memory_monitor2 `cpu_ns`.
pub fn snapshot_ticks_after(cpu_ns: i64) -> u64 {
    if cpu_ns > SNAPSHOT_BUDGET_NS { SLOW_SNAPSHOT_TICKS } else { SNAPSHOT_TICKS }
}

/// Handles to the jobs under `job` whose koids are in `koids`.
fn find_jobs(job: &zx::Job, koids: &[u64], out: &mut Vec<zx::Job>) {
    for child in job.children().unwrap_or_default() {
        if let Ok(handle) = job.get_child(&child, zx::Rights::SAME_RIGHTS) {
            let child_job = zx::Job::from(handle);
            find_jobs(&child_job, koids, out);
            if koids.contains(&child.raw_koid()) {
                out.push(child_job);
            }
        }
    }
}

/// One `fuchsia.memorypressure` watcher for the app's life: the level now,
/// then each change, acknowledged at once as the protocol asks. A provider
/// that goes after answering leaves the level unknown, not stale, and is
/// registered with again ([`Health`]); one that never answered is not routed.
async fn watch_pressure(out: mpsc::UnboundedSender<Update>) {
    let mut health = Health::default();
    loop {
        let heard = watch_pressure_once(&out).await;
        // The app is going: nobody reads the level any more.
        if out.is_closed() {
            return;
        }
        let now = now_ns();
        if heard {
            health.ok();
            if out.unbounded_send(Update::Pressure(None)).is_err() {
                return;
            }
        }
        match health.failed(now, true) {
            Failure::Gone => {
                log::warn!("M1: {} unavailable: never answered", Source::Pressure.describe());
                let _ = out.unbounded_send(Update::Unavailable(Source::Pressure));
                return;
            }
            Failure::Retry(after_s) => {
                log::warn!("M1: the memory pressure watcher closed; again in {after_s} s");
                fasync::Timer::new(fasync::MonotonicDuration::from_seconds(after_s as i64)).await;
            }
        }
    }
}

/// One registration, until the watcher closes: whether it heard a level.
async fn watch_pressure_once(out: &mpsc::UnboundedSender<Update>) -> bool {
    let Ok(provider) = connect_to_protocol::<fpressure::ProviderMarker>() else { return false };
    let (client, mut stream) = fidl::endpoints::create_request_stream::<fpressure::WatcherMarker>();
    if provider.register_watcher(client).is_err() {
        return false;
    }
    let mut heard = false;
    while let Some(request) = stream.next().await {
        let Ok(fpressure::WatcherRequest::OnLevelChanged { level, responder }) = request else {
            break;
        };
        heard = true;
        let _ = responder.send();
        if out.unbounded_send(Update::Pressure(Some(Pressure::from(level)))).is_err() {
            break;
        }
    }
    heard
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_page_records_resources_and_adds_its_own_sources() {
        let r: Vec<Due> = (0..6).map(|t| due(Page::Resources, t, SNAPSHOT_TICKS)).collect();
        assert!(r.iter().all(|d| d.machine && !d.walk && !d.snapshot && !d.graphics));
        assert_eq!(
            r.iter().map(|d| d.disk_and_network).collect::<Vec<_>>(),
            [true, true, true, false, true, false]
        );

        let a: Vec<Due> = (0..11).map(|t| due(Page::Apps, t, SNAPSHOT_TICKS)).collect();
        // Resources' charts keep recording on the other pages.
        for (t, d) in a.iter().enumerate() {
            assert!(d.machine && !d.processes);
            assert_eq!(d.disk_and_network, t % 2 == 0 || t == 1, "tick {t}");
        }
        assert_eq!(
            a.iter().map(|d| d.snapshot).collect::<Vec<_>>(),
            [true, false, false, false, false, true, false, false, false, false, true]
        );
        assert!(
            a[0].walk && a[1].walk && a[2].walk && !a[3].walk,
            "tick 1 gives the second reading"
        );
        assert_eq!(a[3].graphics, a[3].walk);

        let p = due(Page::Processes, 2, SNAPSHOT_TICKS);
        assert!(p.walk && p.processes && !p.graphics);
        assert!(p.machine && p.disk_and_network);

        let slow: Vec<bool> =
            (0..11).map(|t| due(Page::Apps, t, SLOW_SNAPSHOT_TICKS).snapshot).collect();
        assert_eq!(slow.iter().filter(|s| **s).count(), 2, "ticks 0 and 10");
    }

    #[test]
    fn a_refresh_reads_the_snapshot_and_rebuilds_the_page_on_any_tick() {
        let odd = due(Page::Apps, 3, SNAPSHOT_TICKS);
        assert!(!odd.snapshot && !odd.walk);
        let r = refreshed(Page::Apps, odd);
        assert!(r.snapshot && r.walk && r.graphics && !r.processes && r.machine);
        let r = refreshed(Page::Processes, due(Page::Processes, 3, SNAPSHOT_TICKS));
        assert!(r.snapshot && r.walk && r.processes && !r.graphics);
        let r = due(Page::Resources, 3, SNAPSHOT_TICKS);
        assert_eq!(refreshed(Page::Resources, r), r, "Resources reads no snapshot");
    }

    #[test]
    fn an_expensive_snapshot_slows_the_interval_until_one_is_cheap() {
        assert_eq!(snapshot_ticks_after(SNAPSHOT_BUDGET_NS), SNAPSHOT_TICKS, "at budget is within");
        assert_eq!(snapshot_ticks_after(SNAPSHOT_BUDGET_NS + 1), SLOW_SNAPSHOT_TICKS);
        assert_eq!(snapshot_ticks_after(0), SNAPSHOT_TICKS);
    }
}
