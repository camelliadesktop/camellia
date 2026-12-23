// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! §4.1-§4.2: memory_monitor2's snapshot (`MemoryMonitor.
//! GetAbridgedSnapshot`), made into rows.
//!
//! The snapshot is raw: principals (components, and parts runners report),
//! the kernel objects (jobs, processes, VMOs) and who claims which. The
//! platform's own `attribution_processing` (what `ffx profile memory
//! components` uses) resolves the claims into each principal's Private,
//! Scaled and Total. This module adds what the CPU walk needs: each
//! principal's **jobs** -- the ones it claims and their descendants, down to
//! a job another principal claims (memory attribution stops at the same
//! place) -- and the processes in them.

use crate::classify::{Class, classify};
use anyhow::{Context, Error, bail};
use attribution_processing::{AttributionData, ZXName, attribute_vmos};
use fidl_fuchsia_memory_attribution_plugin as fplugin;
use std::collections::{HashMap, HashSet};

/// The bytes `GetSnapshot` / `GetAbridgedSnapshot` wrote to the socket:
/// a persisted `Snapshot`, zstd-compressed.
/// The most a snapshot may decompress to: eight times the sampler's 16 MiB
/// cap on the compressed read, far above any busy machine's, and a bound on
/// what a corrupt or runaway stream can make us hold.
pub const MAX_DECOMPRESSED_BYTES: u64 = 128 << 20;

pub fn decode(compressed: &[u8]) -> Result<fplugin::Snapshot, Error> {
    decode_at_most(compressed, MAX_DECOMPRESSED_BYTES)
}

fn decode_at_most(compressed: &[u8], max: u64) -> Result<fplugin::Snapshot, Error> {
    use std::io::Read as _;
    let mut data = Vec::new();
    zstd::Decoder::new(compressed)
        .context("decompressing the snapshot")?
        .take(max + 1)
        .read_to_end(&mut data)
        .context("decompressing the snapshot")?;
    if data.len() as u64 > max {
        anyhow::bail!("the snapshot decompresses to more than {max} bytes");
    }
    fidl::unpersist(&data).context("decoding the snapshot")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Process {
    pub koid: u64,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Principal {
    pub id: u64,
    /// A component's moniker, or a part's name.
    pub name: String,
    pub is_component: bool,
    /// A part is its nearest component ancestor's.
    pub class: Class,
    /// Committed bytes: only this principal's; its fair share of what it
    /// shares (the UI's "Memory", §4.1); everything it can reach.
    pub private: u64,
    pub scaled: u64,
    pub total: u64,
    /// Its jobs and their descendants, for `ZX_INFO_TASK_RUNTIME`.
    pub jobs: Vec<u64>,
    pub processes: Vec<Process>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    /// Largest Scaled first.
    pub principals: Vec<Principal>,
    /// Memory nobody claimed (memory_monitor2 expects 0).
    pub unclaimed: u64,
}

impl Snapshot {
    /// Every job any principal holds, for the walk: each once.
    pub fn all_jobs(&self) -> impl Iterator<Item = u64> + '_ {
        self.principals.iter().flat_map(|p| p.jobs.iter().copied())
    }
}

/// Resolves `snapshot` into rows. Refuses one `attribution_processing`
/// would panic on (a field memory_monitor2 always sets, missing).
pub fn summarize(snapshot: fplugin::Snapshot) -> Result<Snapshot, Error> {
    validate(&snapshot)?;
    let fplugin::Snapshot { attributions, principals, resources, resource_names, .. } = snapshot;
    let (attributions, principals, resources, resource_names) = (
        attributions.unwrap_or_default(),
        principals.unwrap_or_default(),
        resources.unwrap_or_default(),
        resource_names.unwrap_or_default(),
    );
    let names: Vec<ZXName> = resource_names.iter().map(|n| ZXName::from_bytes_lossy(n)).collect();
    let name_of = |index: u64| names[index as usize].as_bstr().to_string();

    // The job tree and the processes' names.
    let mut jobs: HashMap<u64, (Vec<u64>, Vec<u64>)> = HashMap::new();
    let mut process_names: HashMap<u64, String> = HashMap::new();
    for r in &resources {
        let koid = r.koid.unwrap_or_default();
        match &r.resource_type {
            Some(fplugin::ResourceType::Job(job)) => {
                jobs.insert(
                    koid,
                    (
                        job.child_jobs.clone().unwrap_or_default(),
                        job.processes.clone().unwrap_or_default(),
                    ),
                );
            }
            Some(fplugin::ResourceType::Process(_)) => {
                process_names.insert(koid, name_of(r.name_index.unwrap_or_default()));
            }
            _ => {}
        }
    }

    // What each principal passed on: a claim whose source is one principal
    // and subject another gives the resource away. Attribution's rule is
    // that only the end of such a chain holds it (`process_claims`), so a
    // principal that was given a job and gave it on does not keep it.
    let mut given_away: HashSet<(u64, u64)> = HashSet::new();
    for a in &attributions {
        let (source, subject) = (
            a.source.map(|s| s.id).unwrap_or_default(),
            a.subject.map(|s| s.id).unwrap_or_default(),
        );
        if source != subject {
            for r in a.resources.iter().flatten() {
                if let fplugin::ResourceReference::KernelObject(koid) = r {
                    given_away.insert((source, *koid));
                }
            }
        }
    }

    // Who claims which job, and which process, directly.
    let mut claimants: HashMap<u64, HashSet<u64>> = HashMap::new();
    let mut claimed: HashMap<u64, Vec<u64>> = HashMap::new();
    let mut claimed_processes: HashMap<u64, Vec<u64>> = HashMap::new();
    for a in &attributions {
        let source = a.source.map(|s| s.id).unwrap_or_default();
        let subject = a.subject.map(|s| s.id).unwrap_or_default();
        for r in a.resources.iter().flatten() {
            let fplugin::ResourceReference::KernelObject(koid) = r else { continue };
            // A self-claim is never transferred (attribution takes them out
            // of the chain: sharing); only a claim that was given is.
            if source != subject && given_away.contains(&(subject, *koid)) {
                continue;
            }
            if jobs.contains_key(koid) {
                claimants.entry(*koid).or_default().insert(subject);
                claimed.entry(subject).or_default().push(*koid);
            } else if process_names.contains_key(koid) {
                claimed_processes.entry(subject).or_default().push(*koid);
            }
        }
    }
    // A process claimed directly is its claimant's, not its job's holder's:
    // a direct claim is more precise.
    let claimed_directly: HashSet<u64> = claimed_processes.values().flatten().copied().collect();

    // Names, kinds and parents, for classification.
    let described: HashMap<u64, (String, bool, Option<u64>)> = principals
        .iter()
        .map(|p| {
            let (name, is_component) = match &p.description {
                Some(fplugin::Description::Component(m)) => (m.clone(), true),
                Some(fplugin::Description::Part(n)) => (n.clone(), false),
                _ => (String::new(), false),
            };
            (
                p.identifier.map(|i| i.id).unwrap_or_default(),
                (name, is_component, p.parent.map(|i| i.id)),
            )
        })
        .collect();

    // Memory, by the platform's attribution.
    let memory: HashMap<u64, (u64, u64, u64)>;
    let unclaimed;
    {
        let summary = attribute_vmos(AttributionData {
            principals_vec: principals.into_iter().map(Into::into).collect(),
            resources_vec: resources.into_iter().map(Into::into).collect(),
            resource_names: names.clone(),
            attributions: attributions.into_iter().map(Into::into).collect(),
        })
        .summary();
        memory = summary
            .principals
            .iter()
            .map(|p| {
                (p.id, (p.committed_private, p.committed_scaled.round() as u64, p.committed_total))
            })
            .collect();
        unclaimed = summary.unclaimed;
    }

    let mut rows: Vec<Principal> = described
        .iter()
        .map(|(&id, (name, is_component, _))| {
            let jobs_of = job_closure(id, claimed.get(&id).map(Vec::as_slice), &jobs, &claimants);
            let mut koids: Vec<u64> = jobs_of
                .iter()
                .filter_map(|job| jobs.get(job))
                .flat_map(|(_, processes)| processes.iter().copied())
                .filter(|koid| !claimed_directly.contains(koid))
                .chain(claimed_processes.get(&id).into_iter().flatten().copied())
                .collect();
            koids.sort_unstable();
            koids.dedup();
            let processes = koids
                .into_iter()
                .map(|koid| Process {
                    koid,
                    name: process_names.get(&koid).cloned().unwrap_or_default(),
                })
                .collect();
            let (private, scaled, total) = memory.get(&id).copied().unwrap_or_default();
            Principal {
                id,
                name: name.clone(),
                is_component: *is_component,
                class: class_of(id, &described),
                private,
                scaled,
                total,
                jobs: jobs_of,
                processes,
            }
        })
        .collect();
    rows.sort_by(|a, b| b.scaled.cmp(&a.scaled).then_with(|| a.name.cmp(&b.name)));
    Ok(Snapshot { principals: rows, unclaimed })
}

/// A component by its moniker; a part by its nearest component ancestor.
fn class_of(id: u64, described: &HashMap<u64, (String, bool, Option<u64>)>) -> Class {
    let mut at = Some(id);
    // The principal hierarchy is a tree; bound the walk all the same.
    for _ in 0..=described.len() {
        let Some((name, is_component, parent)) = at.and_then(|id| described.get(&id)) else {
            break;
        };
        if *is_component {
            return classify(name);
        }
        at = *parent;
    }
    Class::System
}

/// `principal`'s jobs: the ones it claims and their descendants, not
/// descending into a job another principal claims (attribution's own rule:
/// a direct claim is more precise than one propagated from above).
fn job_closure(
    principal: u64,
    roots: Option<&[u64]>,
    jobs: &HashMap<u64, (Vec<u64>, Vec<u64>)>,
    claimants: &HashMap<u64, HashSet<u64>>,
) -> Vec<u64> {
    let claimed_by_other =
        |job: &u64| claimants.get(job).is_some_and(|c| c.iter().any(|&s| s != principal));
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut frontier: Vec<u64> = roots.unwrap_or_default().to_vec();
    while let Some(job) = frontier.pop() {
        if !seen.insert(job) {
            continue;
        }
        out.push(job);
        if let Some((children, _)) = jobs.get(&job) {
            frontier.extend(children.iter().filter(|c| !claimed_by_other(c)));
        }
    }
    out.sort_unstable();
    out
}

/// What `attribution_processing` unwraps, panics on or loops on, checked:
/// a snapshot that would is refused, not processed (§10.7). Its producer is
/// the platform's memory_monitor2, so this is insurance, not a trust
/// boundary; claim cycles (an `expect` deep in its claim resolution) are
/// left to it, as `ffx profile memory` leaves them.
fn validate(s: &fplugin::Snapshot) -> Result<(), Error> {
    let names = s.resource_names.as_ref().context("the snapshot has no resource names")?.len();
    for p in s.principals.iter().flatten() {
        match p.description {
            None
            | Some(fplugin::Description::Component(_))
            | Some(fplugin::Description::Part(_)) => {}
            // Its conversion is `unreachable!()` for any other.
            Some(_) => bail!("a principal has an unknown kind of description"),
        }
        if p.identifier.context("a principal has no id")?.id == 0 {
            bail!("a principal has id 0");
        }
        match p.principal_type {
            Some(fplugin::PrincipalType::Runnable | fplugin::PrincipalType::Part) => {}
            _ => bail!("a principal has no known type"),
        }
        if p.parent.is_some_and(|parent| parent.id == 0) {
            bail!("a principal's parent has id 0");
        }
    }
    for r in s.resources.iter().flatten() {
        let koid = r.koid.context("a resource has no koid")?;
        if r.name_index.context("a resource has no name")? as usize >= names {
            bail!("resource {koid} names past the name table");
        }
        match r.resource_type.as_ref().context("a resource has no type")? {
            fplugin::ResourceType::Job(_) | fplugin::ResourceType::Process(_) => {}
            fplugin::ResourceType::Vmo(v) => {
                let fields = [
                    v.private_committed_bytes,
                    v.private_populated_bytes,
                    v.scaled_committed_bytes,
                    v.scaled_populated_bytes,
                    v.total_committed_bytes,
                    v.total_populated_bytes,
                ];
                if fields.iter().any(Option::is_none) {
                    bail!("VMO {koid} lacks a size");
                }
            }
            _ => bail!("resource {koid} has an unknown type"),
        }
    }
    validate_vmo_parents(s)?;
    for a in s.attributions.as_ref().context("the snapshot has no attributions")? {
        let (source, subject) = (
            a.source.context("an attribution has no source")?,
            a.subject.context("an attribution has no subject")?,
        );
        if source.id == 0 || subject.id == 0 {
            bail!("an attribution names principal 0");
        }
        for r in a.resources.as_ref().context("an attribution has no resources")? {
            match r {
                fplugin::ResourceReference::KernelObject(_)
                | fplugin::ResourceReference::ProcessMapped(_) => {}
                _ => bail!("an attribution names an unknown kind of resource"),
            }
        }
    }
    Ok(())
}

/// The walk `attribute_vmos` makes up from each VMO with no pages of its
/// own: it panics on a parent of 0 or one that is a job or a process, and
/// never ends on a cycle that does not pass through the VMO it started at.
fn validate_vmo_parents(s: &fplugin::Snapshot) -> Result<(), Error> {
    let mut vmo_parent: HashMap<u64, Option<u64>> = HashMap::new();
    let mut tasks: HashSet<u64> = HashSet::new();
    for r in s.resources.iter().flatten() {
        let koid = r.koid.unwrap_or_default();
        match &r.resource_type {
            Some(fplugin::ResourceType::Vmo(v)) => {
                vmo_parent.insert(koid, v.parent);
            }
            Some(_) => {
                tasks.insert(koid);
            }
            None => {}
        }
    }
    for r in s.resources.iter().flatten() {
        let Some(fplugin::ResourceType::Vmo(v)) = &r.resource_type else { continue };
        if v.total_populated_bytes.unwrap_or_default() != 0 {
            continue;
        }
        let start = r.koid.unwrap_or_default();
        let mut current = v.parent;
        let mut steps = 0usize;
        while let Some(parent) = current {
            if parent == 0 {
                bail!("VMO {start}'s ancestry names koid 0");
            }
            if parent == start {
                break;
            }
            if tasks.contains(&parent) {
                bail!("VMO {start}'s ancestry names a job or a process");
            }
            let Some(&next) = vmo_parent.get(&parent) else { break };
            steps += 1;
            if steps > vmo_parent.len() {
                bail!("VMO {start}'s ancestry is a cycle");
            }
            current = next;
        }
    }
    Ok(())
}

/// A small system, for this module's tests and [`crate::apps`]'.
#[cfg(test)]
pub(crate) mod fixture {
    use super::*;

    pub const CM: u64 = 1;
    pub const WM: u64 = 2;
    pub const HELLO: u64 = 3;
    pub const HELLO_CACHE: u64 = 4;
    pub const HELLO_CHILD: u64 = 5;

    pub const HELLO_MONIKER: &str = "core/session-manager/session:session/user:session/elements:org.camelliadesktop.CosmicHello";

    // Jobs: component_manager's 100 holds the WM's 200 and Hello's 300;
    // Hello's job has an unclaimed child job 400 and the claimed job 500 of
    // Hello's own child component.
    // Processes: 210 (WM), 310 (Hello), 410 (Hello's helper), 510.
    // VMOs: 211 the WM's alone; 212 shared by the WM and Hello; 311 Hello's.

    fn principal(
        id: u64,
        d: fplugin::Description,
        t: fplugin::PrincipalType,
        parent: Option<u64>,
    ) -> fplugin::Principal {
        fplugin::Principal {
            identifier: Some(fplugin::PrincipalIdentifier { id }),
            description: Some(d),
            principal_type: Some(t),
            parent: parent.map(|id| fplugin::PrincipalIdentifier { id }),
            ..Default::default()
        }
    }

    fn job(koid: u64, name: u64, child_jobs: &[u64], processes: &[u64]) -> fplugin::Resource {
        fplugin::Resource {
            koid: Some(koid),
            name_index: Some(name),
            resource_type: Some(fplugin::ResourceType::Job(fplugin::Job {
                child_jobs: Some(child_jobs.to_vec()),
                processes: Some(processes.to_vec()),
                ..Default::default()
            })),
            ..Default::default()
        }
    }

    fn process(koid: u64, name: u64, vmos: &[u64]) -> fplugin::Resource {
        fplugin::Resource {
            koid: Some(koid),
            name_index: Some(name),
            resource_type: Some(fplugin::ResourceType::Process(fplugin::Process {
                vmos: Some(vmos.to_vec()),
                ..Default::default()
            })),
            ..Default::default()
        }
    }

    pub fn vmo(koid: u64, bytes: u64) -> fplugin::Resource {
        fplugin::Resource {
            koid: Some(koid),
            name_index: Some(0),
            resource_type: Some(fplugin::ResourceType::Vmo(fplugin::Vmo {
                private_committed_bytes: Some(bytes),
                private_populated_bytes: Some(bytes),
                scaled_committed_bytes: Some(bytes),
                scaled_populated_bytes: Some(bytes),
                total_committed_bytes: Some(bytes),
                total_populated_bytes: Some(bytes),
                ..Default::default()
            })),
            ..Default::default()
        }
    }

    pub fn claim(source: u64, subject: u64, koids: &[u64]) -> fplugin::Attribution {
        fplugin::Attribution {
            source: Some(fplugin::PrincipalIdentifier { id: source }),
            subject: Some(fplugin::PrincipalIdentifier { id: subject }),
            resources: Some(
                koids.iter().map(|&k| fplugin::ResourceReference::KernelObject(k)).collect(),
            ),
            ..Default::default()
        }
    }

    fn name(s: &str) -> [u8; 32] {
        let mut out = [0u8; 32];
        out[..s.len()].copy_from_slice(s.as_bytes());
        out
    }

    pub fn snapshot() -> fplugin::Snapshot {
        use fplugin::Description::{Component, Part};
        use fplugin::PrincipalType::{Part as P, Runnable as R};
        fplugin::Snapshot {
            principals: Some(vec![
                principal(CM, Component("<component_manager>".into()), R, None),
                principal(
                    WM,
                    Component("core/session-manager/session:session/camellia_wm".into()),
                    R,
                    Some(CM),
                ),
                principal(HELLO, Component(HELLO_MONIKER.into()), R, Some(CM)),
                principal(HELLO_CACHE, Part("hello-cache".into()), P, Some(HELLO)),
                principal(HELLO_CHILD, Component(format!("{HELLO_MONIKER}/worker")), R, Some(CM)),
            ]),
            resources: Some(vec![
                job(100, 1, &[200, 300], &[]),
                job(200, 1, &[], &[210]),
                job(300, 1, &[400, 500], &[310]),
                job(400, 1, &[], &[410]),
                job(500, 1, &[], &[510]),
                process(210, 2, &[211, 212]),
                process(310, 3, &[212, 311]),
                process(410, 4, &[]),
                process(510, 5, &[]),
                vmo(211, 4096),
                vmo(212, 8192),
                vmo(311, 16384),
            ]),
            resource_names: Some(vec![
                name("vmo"),
                name("job"),
                name("camellia_wm"),
                name("cosmic_hello_app"),
                name("helper"),
                name("worker"),
            ]),
            attributions: Some(vec![
                claim(CM, CM, &[100]),
                claim(CM, WM, &[200]),
                claim(CM, HELLO, &[300]),
                claim(CM, HELLO_CHILD, &[500]),
                claim(HELLO, HELLO_CACHE, &[311]),
            ]),
            ..Default::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fixture::*;
    use super::*;

    fn row(s: &Snapshot, id: u64) -> &Principal {
        s.principals.iter().find(|p| p.id == id).unwrap()
    }

    #[test]
    fn jobs_stop_where_another_principal_claims_and_processes_follow() {
        let s = summarize(snapshot()).unwrap();
        assert_eq!(s.principals.len(), 5);
        // component_manager's job only: the WM's and Hello's are theirs.
        assert_eq!(row(&s, CM).jobs, [100]);
        assert!(row(&s, CM).processes.is_empty());
        assert_eq!(row(&s, WM).jobs, [200]);
        assert_eq!(row(&s, WM).processes, [Process { koid: 210, name: "camellia_wm".into() }]);
        // Hello: its job and the unclaimed child, not its child component's.
        let hello = row(&s, HELLO);
        assert_eq!(hello.jobs, [300, 400]);
        let mut names: Vec<_> = hello.processes.iter().map(|p| p.name.as_str()).collect();
        names.sort();
        assert_eq!(names, ["cosmic_hello_app", "helper"]);
        assert_eq!(row(&s, HELLO_CHILD).jobs, [500]);
        // A part has no jobs of its own.
        assert!(row(&s, HELLO_CACHE).jobs.is_empty());
        let mut all: Vec<u64> = s.all_jobs().collect();
        all.sort();
        assert_eq!(all, [100, 200, 300, 400, 500]);
    }

    #[test]
    fn a_job_given_on_belongs_to_the_end_of_the_chain_only() {
        // Hello was given job 300 and gives it to its part.
        let mut snap = snapshot();
        snap.attributions.as_mut().unwrap().push(claim(HELLO, HELLO_CACHE, &[300]));
        let s = summarize(snap).unwrap();
        assert!(row(&s, HELLO).jobs.is_empty(), "Hello gave its job on");
        assert_eq!(row(&s, HELLO_CACHE).jobs, [300, 400]);
        let mut all: Vec<u64> = s.all_jobs().collect();
        all.sort();
        assert_eq!(all, [100, 200, 300, 400, 500], "each job once");
    }

    #[test]
    fn a_self_claim_is_kept_when_the_job_is_also_given_on() {
        // Hello claims job 300 itself (sharing) and gives it to its part:
        // attribution never transfers a self-claim, so both hold it.
        let mut snap = snapshot();
        let a = snap.attributions.as_mut().unwrap();
        a.push(claim(HELLO, HELLO, &[300]));
        a.push(claim(HELLO, HELLO_CACHE, &[300]));
        let s = summarize(snap).unwrap();
        assert!(row(&s, HELLO).jobs.contains(&300), "its own claim stays");
        assert!(row(&s, HELLO_CACHE).jobs.contains(&300));
    }

    #[test]
    fn a_snapshot_that_decompresses_past_the_cap_is_refused() {
        let data = fidl::persist(&snapshot()).unwrap();
        let compressed = zstd::encode_all(&data[..], 0).unwrap();
        assert!(decode_at_most(&compressed, data.len() as u64).is_ok());
        let e = decode_at_most(&compressed, data.len() as u64 - 1).unwrap_err();
        assert!(format!("{e:#}").contains("more than"), "{e:#}");
    }

    #[test]
    fn a_process_claimed_directly_is_its_claimants() {
        // The WM claims Hello's helper process (410, in Hello's job 400).
        let mut snap = snapshot();
        snap.attributions.as_mut().unwrap().push(claim(CM, WM, &[410]));
        let s = summarize(snap).unwrap();
        let koids = |id| row(&s, id).processes.iter().map(|p| p.koid).collect::<Vec<_>>();
        assert_eq!(koids(WM), [210, 410]);
        assert_eq!(koids(HELLO), [310], "not counted twice");
    }

    #[test]
    fn classes_follow_monikers_and_a_part_its_component() {
        let s = summarize(snapshot()).unwrap();
        let hello = Class::App("org.camelliadesktop.CosmicHello".into());
        assert_eq!(row(&s, CM).class, Class::System);
        assert_eq!(row(&s, WM).class, Class::Session);
        assert_eq!(row(&s, HELLO).class, hello);
        assert_eq!(row(&s, HELLO_CHILD).class, hello);
        assert_eq!(row(&s, HELLO_CACHE).class, hello);
        assert!(!row(&s, HELLO_CACHE).is_component);
        assert_eq!(row(&s, HELLO_CACHE).name, "hello-cache");
    }

    #[test]
    fn memory_is_the_platforms_attribution() {
        let s = summarize(snapshot()).unwrap();
        // The WM alone holds 211; it shares 212 with Hello: half of it scaled.
        let wm = row(&s, WM);
        assert_eq!((wm.private, wm.scaled, wm.total), (4096, 4096 + 4096, 4096 + 8192));
        // Hello's part claims 311 directly, which beats Hello's propagated claim.
        let cache = row(&s, HELLO_CACHE);
        assert_eq!((cache.private, cache.scaled, cache.total), (16384, 16384, 16384));
        let hello = row(&s, HELLO);
        assert_eq!((hello.private, hello.scaled, hello.total), (0, 4096, 8192));
        assert_eq!(s.unclaimed, 0);
        // Largest Scaled first.
        assert_eq!(s.principals[0].id, HELLO_CACHE);
        assert_eq!(s.principals[1].id, WM);
    }

    #[test]
    fn a_snapshot_round_trips_through_the_sockets_encoding() {
        let bytes = fidl::persist(&snapshot()).unwrap();
        let compressed = zstd::encode_all(&bytes[..], 0).unwrap();
        assert_eq!(decode(&compressed).unwrap(), snapshot());
        assert!(decode(b"not zstd").is_err());
        let garbage = zstd::encode_all(&b"not a snapshot"[..], 0).unwrap();
        assert!(decode(&garbage).is_err());
    }

    #[test]
    fn a_snapshot_the_platform_code_would_panic_on_is_refused() {
        let mut s = snapshot();
        s.resources.as_mut().unwrap().push(fplugin::Resource {
            resource_type: Some(fplugin::ResourceType::Vmo(fplugin::Vmo::default())),
            koid: Some(999),
            name_index: Some(0),
            ..Default::default()
        });
        assert!(summarize(s).unwrap_err().to_string().contains("lacks a size"));

        let mut s = snapshot();
        s.resources.as_mut().unwrap().push(vmo(998, 1));
        s.resources.as_mut().unwrap().last_mut().unwrap().name_index = Some(6);
        assert!(summarize(s).unwrap_err().to_string().contains("past the name table"));

        let mut s = snapshot();
        s.principals.as_mut().unwrap()[0].identifier = Some(fplugin::PrincipalIdentifier { id: 0 });
        assert!(summarize(s).is_err());

        let mut s = snapshot();
        s.attributions = None;
        assert!(summarize(s).is_err());

        let mut s = snapshot();
        s.principals.as_mut().unwrap()[1].principal_type = None;
        assert!(summarize(s).is_err());

        let mut s = snapshot();
        s.principals.as_mut().unwrap()[2].description =
            Some(fplugin::Description::unknown_variant_for_testing());
        assert!(summarize(s).unwrap_err().to_string().contains("unknown kind of description"));

        // A VMO with no pages of its own is walked up its ancestry.
        let with_parent = |koid: u64, parent: u64| {
            let mut v = vmo(koid, 0);
            if let Some(fplugin::ResourceType::Vmo(inner)) = &mut v.resource_type {
                inner.parent = Some(parent);
            }
            v
        };
        let refused = |extra: Vec<fplugin::Resource>| {
            let mut s = snapshot();
            s.resources.as_mut().unwrap().extend(extra);
            summarize(s).err().map(|e| e.to_string())
        };
        assert!(refused(vec![with_parent(900, 0)]).unwrap().contains("koid 0"));
        assert!(refused(vec![with_parent(900, 210)]).unwrap().contains("job or a process"));
        // 900 -> 901 -> 902 -> 901: never back to 900, so never ends.
        let cycle = vec![with_parent(900, 901), with_parent(901, 902), with_parent(902, 901)];
        assert!(refused(cycle).unwrap().contains("a cycle"));
        // What the platform code handles: a VMO its own parent, a parent
        // outside the snapshot, a parent with pages of its own.
        assert_eq!(refused(vec![with_parent(900, 900)]), None);
        assert_eq!(refused(vec![with_parent(900, 12345)]), None);
        assert_eq!(refused(vec![with_parent(900, 211)]), None);

        // An empty but well-formed snapshot is fine.
        let empty = fplugin::Snapshot {
            principals: Some(vec![]),
            resources: Some(vec![]),
            resource_names: Some(vec![]),
            attributions: Some(vec![]),
            ..Default::default()
        };
        assert_eq!(summarize(empty).unwrap(), Snapshot::default());
    }
}
