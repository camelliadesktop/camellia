// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! DEBT14: who owns the runtime's tasks.
//!
//! Every task the runtime spawns on its fasync worker has an owner, and the
//! owner's lifetime is the task's:
//!
//! - **a window's** scope (`WindowRuntime::scope`): work for that window --
//!   its pumps, its shell-visibility watch -- ends when the window does;
//! - **an applet's** scope (a child of [`applets`], owned by the applet's
//!   registry entry, `shell.rs`): its view watcher, pointer injector and
//!   execution events end when the applet is removed or relaunched;
//! - **the runtime's**: work that outlives any one window -- the services
//!   the process serves, the theme and font feeds, the shell's long-lived
//!   watches, a closing window's fade, jobs sent with `run_on_worker`. One
//!   root scope, owned by `run_runtime` for the worker's life, with a named
//!   child per kind of work so a task dump says what each task is for.
//!
//! The root is created once, on the worker, before anything is spawned
//! ([`install`]). A handle used after its scope has gone spawns nothing,
//! which is the right outcome as the process exits.

use fuchsia_async as fasync;
use std::sync::OnceLock;

/// The runtime's named scopes, children of the root that `run_runtime` owns.
struct Scopes {
    services: fasync::ScopeHandle,
    feeds: fasync::ScopeHandle,
    shell: fasync::ScopeHandle,
    windows: fasync::ScopeHandle,
    jobs: fasync::ScopeHandle,
    applets: fasync::ScopeHandle,
}

static SCOPES: OnceLock<Scopes> = OnceLock::new();

/// Create the named children of `root`. The children are detached into the
/// root -- owned by it, ended when it is dropped -- so `run_runtime` holds one
/// value for all of them. A second call is ignored: there is one runtime per
/// process (`RUNTIME_TX`).
pub(crate) fn install(root: &fasync::Scope) {
    let child = |name: &str| {
        let scope = root.new_child_with_name(name.to_string());
        let handle = scope.to_handle();
        scope.detach();
        handle
    };
    let _ = SCOPES.set(Scopes {
        services: child("services"),
        feeds: child("feeds"),
        shell: child("shell"),
        windows: child("windows"),
        jobs: child("jobs"),
        applets: child("applets"),
    });
}

/// The handle for one kind of work. Before [`install`] (no runtime yet) the
/// scope of whatever task is running, so a misuse is still owned somewhere.
fn get(pick: fn(&Scopes) -> &fasync::ScopeHandle) -> fasync::ScopeHandle {
    SCOPES.get().map(|s| pick(s).clone()).unwrap_or_else(fasync::Scope::current)
}

/// The protocols this process serves (`ViewProvider`, `DocumentHandler`, the
/// outgoing directory).
pub(crate) fn services() -> fasync::ScopeHandle {
    get(|s| &s.services)
}

/// The theme and font feeds, for the life of the process.
pub(crate) fn feeds() -> fasync::ScopeHandle {
    get(|s| &s.feeds)
}

/// The shell verbs and watches (`shell::Request`) that outlive a window.
pub(crate) fn shell() -> fasync::ScopeHandle {
    get(|s| &s.shell)
}

/// Window lifecycle work that must outlive the window itself (its closing
/// fade, a popup's dismissal pump).
pub(crate) fn windows() -> fasync::ScopeHandle {
    get(|s| &s.windows)
}

/// `run_on_worker` jobs: an application's own FIDL calls.
pub(crate) fn jobs() -> fasync::ScopeHandle {
    get(|s| &s.jobs)
}

/// A new scope for one applet, owned by its registry entry: dropping it
/// ends every task the applet's embedding started.
pub(crate) fn new_applet(name: &str) -> fasync::Scope {
    get(|s| &s.applets).new_child_with_name(format!("applet:{name}"))
}
