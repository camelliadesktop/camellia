// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Who can quit apps and read the task tree: the component graph's answer,
//! held by test from parsed manifests (`camellia_cml`), the whole chain from
//! core to the monitor (documentation/m1_system_monitor.md §6).

use camellia_cml::Manifest;

fn core_shard() -> Manifest {
    Manifest::parse(include_str!("../meta/camellia_monitor.core_shard.cml"))
}
const SESSION_MANAGER_CML: &str =
    include_str!("../../../session/bin/session_manager/meta/session_manager.cml");
fn session_manager() -> Manifest {
    Manifest::parse(SESSION_MANAGER_CML)
}
fn session() -> Manifest {
    Manifest::parse(include_str!("../../session/meta/camellia_session.cml"))
}
fn wm() -> Manifest {
    Manifest::parse(include_str!("../../camellia_wm/meta/camellia_wm.cml"))
}
fn app_host() -> Manifest {
    Manifest::parse(include_str!("../../camellia_app_host/meta/camellia_app_host.cml"))
}
fn monitor() -> Manifest {
    Manifest::parse(include_str!("../meta/camellia_monitor_app.cml"))
}
fn panel() -> Manifest {
    Manifest::parse(include_str!("../../camellia_panel/meta/camellia_panel.cml"))
}
fn applet() -> Manifest {
    Manifest::parse(include_str!("../../camellia_monitor_applet/meta/camellia_monitor_applet.cml"))
}
/// component_manager's eng security policy (blessed
/// `component-policy-monitor.patch`).
const ENG_POLICY: &str =
    include_str!("../../../security/policy/component_manager_policy_eng.json5");

const APP_CONTROL: &str = "camellia.apps.AppControl";
const ROOT_JOB: &str = "fuchsia.kernel.RootJobForInspect";
const MEMORY_MONITOR: &str = "fuchsia.memory.attribution.plugin.MemoryMonitor";
const KERNEL_STATS: &str = "fuchsia.kernel.Stats";
const PRESSURE: &str = "fuchsia.memorypressure.Provider";
/// What reaches the monitor and nothing else in Camellia.
const MONITOR_ONLY: [&str; 3] = [APP_CONTROL, ROOT_JOB, MEMORY_MONITOR];
/// The machine's figures: the monitor's, and (step 6) the panel's monitor
/// applet's, which the WM offers to its shell collection and the panel to
/// that applet alone.
const MACHINE: [&str; 2] = [KERNEL_STATS, PRESSURE];
/// What the monitor reads that others may also be routed.
const SHARED: [&str; 3] = [
    "camellia.accounts.SessionObserver",
    "camellia.settings.Library",
    "fuchsia.diagnostics.ArchiveAccessor",
];
/// What the monitor was once routed and does not use (§10.7): never again.
const NOT_USED: [&str; 1] = ["fuchsia.net.interfaces.State"];
/// `camellia_wm/src/privileged.rs`: `#monitor`'s child.
const MONITOR_MONIKER: &str = "/core/session-manager/session:session/camellia_wm/monitor:monitor";

#[test]
fn the_platform_routes_the_statistics_to_the_session() {
    let shard = core_shard();
    assert_eq!(shard.targets_of(ROOT_JOB), ["#session-manager"]);
    assert_eq!(shard.targets_of(MEMORY_MONITOR), ["#session-manager"]);
    let sm = session_manager();
    assert_eq!(sm.targets_of(ROOT_JOB), ["#session"]);
    assert_eq!(sm.targets_of(MEMORY_MONITOR), ["#session"]);
}

/// The `target_monikers` list of the policy entry for `source_name`.
fn policy_targets(source_name: &str) -> &'static str {
    let entry = ENG_POLICY
        .find(&format!("source_name: \"{source_name}\""))
        .unwrap_or_else(|| panic!("no policy entry for {source_name}"));
    let rest = &ENG_POLICY[entry..];
    let open =
        rest.find("target_monikers: [").expect("target_monikers") + "target_monikers: [".len();
    let close = rest[open..].find(']').expect("the list ends");
    &rest[open..open + close]
}

#[test]
fn the_eng_policy_lets_the_monitor_alone_use_the_root_job() {
    let quoted = format!("\"{MONITOR_MONIKER}\"");
    // In the read-only root job's list, and nowhere else in the policy (not
    // the killable `RootJob`'s, not any other capability's).
    assert!(policy_targets(ROOT_JOB).contains(&quoted), "{MONITOR_MONIKER}");
    assert_eq!(ENG_POLICY.matches(&quoted).count(), 1, "the monitor is named once");
    assert!(!policy_targets("fuchsia.kernel.RootJob").contains("camellia"));
    assert!(
        !ENG_POLICY.contains("camellia_wm/monitor:**") && !ENG_POLICY.contains("camellia_wm/**"),
        "the policy names the monitor's moniker exactly"
    );
}

#[test]
fn the_session_routes_them_to_the_wm_alone() {
    let s = session();
    for p in MONITOR_ONLY.iter().chain([KERNEL_STATS].iter()) {
        assert_eq!(s.targets_of(p), ["#camellia_wm"], "{p}");
    }
    // Memory pressure also reaches the user layer, for WebEngine (BR1: an
    // app granted `web.content`), never another system component.
    assert_eq!(s.targets_of(PRESSURE), ["#camellia_wm", "#user"]);
    assert!(app_host().declares(APP_CONTROL) && app_host().exposes(APP_CONTROL));
    let from_host: Vec<_> = s.offers_of(APP_CONTROL).into_iter().map(|o| o.from).collect();
    assert_eq!(from_host, ["#camellia_app_host"]);
}

/// F33 keeps archivist's accessors in a dictionary: a plain offer of
/// `ArchiveAccessor` from the session's parent resolves to nothing, and a
/// read over it returns no data rather than an error (found on device in
/// step 5).
#[test]
fn the_session_takes_the_accessor_from_the_diagnostics_dictionary() {
    const ACCESSOR: &str = "fuchsia.diagnostics.ArchiveAccessor";
    let to_wm: Vec<_> = session()
        .offers_of(ACCESSOR)
        .into_iter()
        .filter(|o| o.to.contains(&"#camellia_wm".to_string()))
        .map(|o| o.from)
        .collect();
    assert_eq!(to_wm, ["parent/diagnostics-accessors"]);
    assert!(
        SESSION_MANAGER_CML.contains("\"diagnostics-accessors\""),
        "session-manager offers the dictionary to #session"
    );
}

#[test]
fn the_wm_passes_them_to_the_monitor_alone_and_uses_none() {
    let wm = wm();
    assert!(wm.collections().contains(&"monitor".to_string()));
    for p in MONITOR_ONLY {
        assert_eq!(wm.targets_of(p), ["#monitor"], "{p}");
        assert!(wm.use_of(p).is_none(), "the WM itself uses {p}");
    }
    for p in SHARED {
        assert!(wm.targets_of(p).contains(&"#monitor".to_string()), "{p}");
    }
    for p in MACHINE {
        let mut to = wm.targets_of(p);
        to.sort();
        assert_eq!(to, ["#monitor", "#shell"], "{p}");
        assert!(wm.use_of(p).is_none(), "the WM itself uses {p}");
    }
    // The monitor is a window client like Settings: never the shell's
    // protocol, and nothing another privileged app holds.
    let to_monitor = wm.offered_to("#monitor");
    for p in [
        "camellia.window.WindowManager",
        "camellia.apps.AppRestarter",
        "camellia.apps.StoreInstaller",
        "camellia.apps.Catalog",
        "camellia.settings.ConfigManager",
        "camellia.settings.LibraryManager",
        "camellia.accounts.AccountManager",
        "camellia.accounts.Session",
    ] {
        assert!(!to_monitor.contains(&p.to_string()), "#monitor is offered {p}");
    }
}

/// Step 6: of the shell, only the panel's monitor applet gets the machine's
/// figures, and nothing else of the monitor's.
#[test]
fn the_panel_passes_the_figures_to_its_monitor_applet_alone() {
    let panel = panel();
    for p in MACHINE {
        assert_eq!(panel.targets_of(p), ["#monitor"], "{p}");
        assert!(panel.use_of(p).is_none(), "the panel itself uses {p}");
        assert!(applet().use_of(p).is_some(), "the applet uses {p}");
    }
    for p in MONITOR_ONLY.iter().chain(SHARED.iter()) {
        assert!(
            !panel.targets_of(p).contains(&"#monitor".to_string()),
            "the applet is offered {p}"
        );
        assert!(applet().use_of(p).is_none(), "the applet uses {p}");
    }
}

#[test]
fn the_monitor_uses_its_set_and_no_more() {
    let m = monitor();
    for p in MONITOR_ONLY.iter().chain(SHARED.iter()).chain(MACHINE.iter()) {
        assert!(m.use_of(p).is_some(), "the monitor uses {p}");
    }
    assert_eq!(m.use_of(APP_CONTROL).and_then(|u| u.availability), None, "required");
    for p in
        ["camellia.window.WindowManager", "fuchsia.kernel.RootJob"].iter().chain(NOT_USED.iter())
    {
        assert!(m.use_of(p).is_none(), "the monitor uses {p}");
    }
    for p in NOT_USED {
        assert!(!wm().targets_of(p).contains(&"#monitor".to_string()), "the WM offers {p}");
    }
}
