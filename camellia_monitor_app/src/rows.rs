// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! What the Apps and Processes pages list (§5.2): the snapshot's principals
//! joined with the CPU walk's rates and the apps' Inspect readings. Pure;
//! the sampler (`sampler.rs`) builds a [`Components`] on the worker and
//! sends it whole.

use camellia_l10n::fl;
use camellia_monitor::apps::AppUsage;
use camellia_monitor::classify::Class;
use camellia_monitor::cpu::share_of_machine;
use camellia_monitor::graphics::AppGraphics;
use camellia_monitor::rate::Rates;
use camellia_monitor::snapshot::Snapshot;
use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq)]
pub struct ProcessRow {
    pub koid: u64,
    pub name: String,
    /// Share of the machine; `None` before the walk has two readings, or
    /// when the Processes page (which alone walks processes) is not shown.
    pub cpu: Option<f32>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ComponentRow {
    /// The principal's id: unique, where a part's name need not be.
    pub id: u64,
    /// A component's moniker, or a part's name.
    pub name: String,
    pub class: Class,
    /// Scaled committed bytes: what it holds alone plus its share of what
    /// it shares (§4.1).
    pub memory: u64,
    pub cpu: Option<f32>,
    pub processes: Vec<ProcessRow>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AppRow {
    pub app_id: String,
    pub memory: u64,
    pub cpu: Option<f32>,
    /// Its runtime's Inspect; `None` when it publishes none (not a
    /// Camellia runtime, or not read yet).
    pub graphics: Option<AppGraphics>,
    /// sysmem's buffers allocated by its processes; `None` until sysmem's
    /// tree has been read.
    pub graphics_bytes: Option<u64>,
    /// Presents per second over the last interval.
    pub fps: Option<f32>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Components {
    pub components: Vec<ComponentRow>,
    pub apps: Vec<AppRow>,
}

/// The sum of `jobs`' CPU rates as a share of the machine; `None` when no
/// job of them had a rate (the first reading, or every job new).
fn cpu_of(jobs: &[u64], rates: &Rates<u64>, cores: usize) -> Option<f32> {
    if !jobs.iter().any(|j| rates.has_rate(j)) {
        return None;
    }
    Some(share_of_machine(jobs.iter().map(|j| rates.rate(j)).sum(), cores))
}

/// The rows. `job_rates` are CPU nanoseconds per second by job koid;
/// `process_rates`, by process koid, only when processes were walked;
/// `graphics`, `frames` and `graphics_bytes` are by app id; `graphics_bytes`
/// is `None` before sysmem's tree is read (an app missing from it holds no
/// buffers).
#[allow(clippy::too_many_arguments)]
pub fn build(
    snapshot: &Snapshot,
    apps: &[AppUsage],
    job_rates: &Rates<u64>,
    process_rates: Option<&Rates<u64>>,
    cores: usize,
    graphics: &HashMap<String, AppGraphics>,
    frames: &Rates<String>,
    graphics_bytes: Option<&HashMap<String, u64>>,
) -> Components {
    let components = snapshot
        .principals
        .iter()
        .map(|p| ComponentRow {
            id: p.id,
            name: p.name.clone(),
            class: p.class.clone(),
            memory: p.scaled,
            cpu: cpu_of(&p.jobs, job_rates, cores),
            processes: p
                .processes
                .iter()
                .map(|proc| ProcessRow {
                    koid: proc.koid,
                    name: proc.name.clone(),
                    cpu: process_rates
                        .filter(|r| r.has_rate(&proc.koid))
                        .map(|r| share_of_machine(r.rate(&proc.koid), cores)),
                })
                .collect(),
        })
        .collect();
    let apps = apps
        .iter()
        .map(|a| AppRow {
            app_id: a.app_id.clone(),
            memory: a.scaled,
            cpu: cpu_of(&a.jobs, job_rates, cores),
            graphics: graphics.get(&a.app_id).copied(),
            graphics_bytes: graphics_bytes.map(|g| g.get(&a.app_id).copied().unwrap_or(0)),
            fps: frames.has_rate(&a.app_id).then(|| frames.rate(&a.app_id) as f32),
        })
        .collect();
    Components { components, apps }
}

/// The Processes page's three groups (§5.2), in the order shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Apps,
    Session,
    System,
}

impl Group {
    pub const ALL: [Group; 3] = [Group::Apps, Group::Session, Group::System];

    pub fn of(class: &Class) -> Group {
        match class {
            Class::App(_) => Group::Apps,
            Class::Session => Group::Session,
            Class::System => Group::System,
        }
    }

    pub fn title(self) -> String {
        match self {
            Group::Apps => fl!("group-apps"),
            Group::Session => fl!("group-session"),
            Group::System => fl!("group-system"),
        }
    }
}

/// What the Processes page sorts by, largest first.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SortBy {
    #[default]
    Memory,
    Cpu,
}

/// The rows of `group` that match `query` (case ignored, by component name
/// or any process name), sorted. Indices into `rows`.
pub fn visible(rows: &[ComponentRow], group: Group, query: &str, sort: SortBy) -> Vec<usize> {
    let query = query.trim().to_lowercase();
    let mut out: Vec<usize> = rows
        .iter()
        .enumerate()
        .filter(|(_, r)| Group::of(&r.class) == group)
        .filter(|(_, r)| {
            query.is_empty()
                || r.name.to_lowercase().contains(&query)
                || r.processes.iter().any(|p| p.name.to_lowercase().contains(&query))
        })
        .map(|(i, _)| i)
        .collect();
    match sort {
        SortBy::Memory => out.sort_by(|&a, &b| rows[b].memory.cmp(&rows[a].memory)),
        // Not measured yet sorts after every measured row, 0% included.
        SortBy::Cpu => out
            .sort_by(|&a, &b| rows[b].cpu.unwrap_or(-1.0).total_cmp(&rows[a].cpu.unwrap_or(-1.0))),
    }
    out
}

/// The last segment of a moniker, the name a row shows ("camellia_wm" for
/// `core/session-manager/session:session/camellia_wm`, "org.x.App" for
/// `.../elements:org.x.App`).
pub fn short_name(moniker: &str) -> &str {
    let last = moniker.rsplit('/').next().unwrap_or(moniker);
    last.rsplit(':').next().unwrap_or(last)
}

#[cfg(test)]
mod tests {
    use super::*;
    use camellia_monitor::snapshot::{Principal, Process};

    const APP: &str = "org.camelliadesktop.CosmicHello";

    fn principal(name: &str, class: Class, scaled: u64, jobs: &[u64], procs: &[u64]) -> Principal {
        Principal {
            id: jobs.first().copied().unwrap_or(0),
            name: name.to_string(),
            is_component: true,
            class,
            private: scaled,
            scaled,
            total: scaled,
            jobs: jobs.to_vec(),
            processes: procs
                .iter()
                .map(|&koid| Process { koid, name: format!("p{koid}") })
                .collect(),
        }
    }

    fn snapshot() -> Snapshot {
        Snapshot {
            principals: vec![
                principal("core/network/netstack", Class::System, 900, &[10], &[11]),
                principal(
                    "core/session-manager/session:session/camellia_wm",
                    Class::Session,
                    500,
                    &[20],
                    &[21],
                ),
                principal(
                    &format!("core/session-manager/session:session/user:session/elements:{APP}"),
                    Class::App(APP.into()),
                    300,
                    &[30, 31],
                    &[32, 33],
                ),
            ],
            unclaimed: 0,
        }
    }

    /// Two readings 1 s apart: job 10 at half a core, 30 and 31 a quarter
    /// each; job 20 new in the second (no rate).
    fn job_rates() -> Rates<u64> {
        let mut r = Rates::new();
        r.update(0, [(10, 0), (30, 0), (31, 0)]);
        r.update(1_000_000_000, [(10, 500_000_000), (20, 7), (30, 250_000_000), (31, 250_000_000)]);
        r
    }

    #[test]
    fn components_carry_their_jobs_cpu_and_none_before_a_rate() {
        let s = snapshot();
        let c = build(&s, &[], &job_rates(), None, 2, &HashMap::new(), &Rates::new(), None);
        assert_eq!(c.components.len(), 3);
        assert_eq!(c.components[0].cpu, Some(0.25), "half a core of two");
        assert_eq!(c.components[1].cpu, None, "a job seen once has no rate");
        assert_eq!(c.components[2].cpu, Some(0.25), "both jobs summed");
        assert_eq!(c.components[2].memory, 300);
        assert!(c.components[2].processes.iter().all(|p| p.cpu.is_none()), "not walked");
    }

    #[test]
    fn processes_get_cpu_only_when_walked() {
        let s = snapshot();
        let mut procs = Rates::new();
        procs.update(0, [(32, 0)]);
        procs.update(1_000_000_000, [(32, 1_000_000_000), (33, 5)]);
        let c = build(&s, &[], &job_rates(), Some(&procs), 2, &HashMap::new(), &Rates::new(), None);
        let hello = &c.components[2].processes;
        assert_eq!(hello[0].cpu, Some(0.5));
        assert_eq!(hello[1].cpu, None);
    }

    #[test]
    fn apps_join_graphics_and_frames_by_app_id() {
        let s = snapshot();
        let apps = camellia_monitor::apps::apps(&s);
        let mut graphics = HashMap::new();
        let g = AppGraphics { windows: 1, presents_total: 120, ..Default::default() };
        graphics.insert(APP.to_string(), g);
        let bytes = HashMap::from([(APP.to_string(), 9_437_184u64)]);
        let mut frames = Rates::new();
        frames.update(0, [(APP.to_string(), 0)]);
        frames.update(2_000_000_000, [(APP.to_string(), 120)]);
        let c = build(&s, &apps, &job_rates(), None, 2, &graphics, &frames, Some(&bytes));
        assert_eq!(c.apps.len(), 1);
        let row = &c.apps[0];
        assert_eq!(row.app_id, APP);
        assert_eq!(row.memory, 300);
        assert_eq!(row.cpu, Some(0.25));
        assert_eq!(row.graphics, Some(g));
        assert_eq!(row.graphics_bytes, Some(9_437_184));
        let unread = build(&s, &apps, &job_rates(), None, 2, &graphics, &frames, None);
        assert_eq!(unread.apps[0].graphics_bytes, None);
        let none =
            build(&s, &apps, &job_rates(), None, 2, &graphics, &frames, Some(&HashMap::new()));
        assert_eq!(none.apps[0].graphics_bytes, Some(0), "read, and no buffers");
        assert_eq!(row.fps, Some(60.0));
    }

    #[test]
    fn groups_filter_and_sort() {
        let s = snapshot();
        let mut c = build(&s, &[], &job_rates(), None, 2, &HashMap::new(), &Rates::new(), None);
        assert_eq!(visible(&c.components, Group::System, "", SortBy::Memory), [0]);
        assert_eq!(visible(&c.components, Group::Apps, "", SortBy::Memory), [2]);
        assert_eq!(visible(&c.components, Group::Session, "WM", SortBy::Memory), [1], "any case");
        assert_eq!(visible(&c.components, Group::Apps, "p33", SortBy::Memory), [2], "by process");
        assert!(visible(&c.components, Group::Apps, "netstack", SortBy::Memory).is_empty());
        // Two system rows: memory and CPU order differ.
        c.components[1].class = Class::System;
        assert_eq!(visible(&c.components, Group::System, "", SortBy::Memory), [0, 1]);
        c.components[1].cpu = Some(0.9);
        assert_eq!(visible(&c.components, Group::System, "", SortBy::Cpu), [1, 0]);
        // Not measured sorts after a measured 0%.
        c.components[0].cpu = None;
        c.components[1].cpu = Some(0.0);
        assert_eq!(visible(&c.components, Group::System, "", SortBy::Cpu), [1, 0]);
    }

    #[test]
    fn short_names_are_the_last_segment() {
        assert_eq!(short_name("core/network/netstack"), "netstack");
        assert_eq!(short_name("core/session-manager/session:session"), "session");
        assert_eq!(short_name(&format!("a/user:session/elements:{APP}")), APP);
        assert_eq!(short_name("starnix_kernel"), "starnix_kernel");
    }
}
